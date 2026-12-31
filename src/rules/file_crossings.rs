//! File crossings rule.
//!
//! Pawns of the same color start on different files and must capture in order
//! to change file. For every color, we compute the minimum number of captures
//! performed by its pawns, over all the assignments of the pawns on the board
//! to distinct origins.
//! If there are not enough missing opponents, the position is illegal.
//! Otherwise, we refine the upper bounds on the number of captures.

use arrayvec::ArrayVec;
use chess::{BitBoard, Color, File, Piece, Square, ALL_COLORS, ALL_FILES, EMPTY, NUM_FILES};

use super::Rule;
use crate::{analysis::Analysis, Legality::Illegal};

#[derive(Debug)]
pub struct FileCrossingsRule {
    origins_counter: usize,
    pawn_capture_distances_counter: usize,
    nb_captures_counter: usize,
}

impl Rule for FileCrossingsRule {
    fn new() -> Self {
        FileCrossingsRule {
            origins_counter: 0,
            pawn_capture_distances_counter: 0,
            nb_captures_counter: 0,
        }
    }

    fn update(&mut self, analysis: &Analysis) {
        self.origins_counter = analysis.origins.counter();
        self.pawn_capture_distances_counter = analysis.pawn_capture_distances.counter();
        self.nb_captures_counter = analysis.nb_captures.counter();
    }

    fn is_applicable(&self, analysis: &Analysis) -> bool {
        self.origins_counter != analysis.origins.counter()
            || self.pawn_capture_distances_counter != analysis.pawn_capture_distances.counter()
            || self.nb_captures_counter != analysis.nb_captures.counter()
    }

    fn apply(&self, analysis: &mut Analysis) -> bool {
        let mut progress = false;

        for color in ALL_COLORS {
            let nb_missing_opponents = 16 - analysis.board.color_combined(!color).popcnt() as i32;
            let costs = PawnCosts::new(analysis, color);

            let officer_origins: Vec<Square> = ALL_FILES
                .iter()
                .map(|&file| Square::make_square(color.to_my_backrank(), file))
                .collect();
            let officers_lb: i32 = officer_origins
                .iter()
                .map(|&square| analysis.nb_captures_lower_bound(square))
                .sum();

            // the minimum number of captures performed by our pawns
            let Some((pawns_lb, others_lb)) = costs.min_totals() else {
                // no valid assignment of pawns to origins exists
                analysis.result = Some(Illegal);
                return true;
            };

            if pawns_lb + officers_lb > nb_missing_opponents {
                analysis.result = Some(Illegal);
                return true;
            }

            // refine the upper bounds of officers
            for &square in officer_origins.iter() {
                let others = pawns_lb + officers_lb - analysis.nb_captures_lower_bound(square);
                progress |=
                    analysis.update_captures_upper_bound(square, nb_missing_opponents - others);
            }

            // refine the upper bounds of pawns, excluding their own contribution
            for file in ALL_FILES {
                let square = Square::make_square(color.to_second_rank(), file);
                let others = officers_lb + others_lb[file.to_index()];
                progress |=
                    analysis.update_captures_upper_bound(square, nb_missing_opponents - others);
            }
        }

        progress
    }
}

/// The costs (lower bounds on the number of captures) of the pawn origins of
/// a given color, depending on which pawn on the board (if any) they are
/// assigned to.
pub(super) struct PawnCosts {
    /// The squares of the pawns on the board.
    pub(super) squares: Vec<Square>,

    /// `assigned[i][f]` is the cost of assigning the `i`-th pawn on the board
    /// to the origin on file `f`, or `None` if this assignment is impossible.
    assigned: Vec<[Option<i32>; NUM_FILES]>,

    /// `unassigned[f]` is the cost of the origin on file `f` not corresponding
    /// to any pawn on the board.
    unassigned: [i32; NUM_FILES],
}

/// An assignment of the pawns on the board (of a certain color) to distinct
/// origins.
#[derive(Debug, Clone)]
pub(super) struct Assignment {
    /// `files[i]` is the index of the origin file of the `i`-th pawn.
    pub(super) files: ArrayVec<usize, NUM_FILES>,

    /// `costs[f]` is the cost of the origin on file `f` under this assignment.
    pub(super) costs: [i32; NUM_FILES],

    /// The squares of the pawns that are on their origin file.
    pub(super) stayers: BitBoard,
}

impl PawnCosts {
    pub(super) fn new(analysis: &Analysis, color: Color) -> Self {
        let pawns = analysis.board.pieces(Piece::Pawn) & analysis.board.color_combined(color);
        let origin = |file: File| Square::make_square(color.to_second_rank(), file);
        let unassigned =
            core::array::from_fn(|f| analysis.nb_captures_lower_bound(origin(ALL_FILES[f])));
        let assigned = pawns
            .into_iter()
            .map(|square| {
                core::array::from_fn(|f| {
                    let file = ALL_FILES[f];
                    let distance = analysis.pawn_capture_distances(color, file, square);
                    if analysis.origins(square) & BitBoard::from_square(origin(file)) == EMPTY
                        || distance >= 16
                    {
                        None
                    } else {
                        Some(std::cmp::max(distance as i32, unassigned[f]))
                    }
                })
            })
            .collect();
        PawnCosts {
            squares: pawns.into_iter().collect(),
            assigned,
            unassigned,
        }
    }

    /// All the assignments of the pawns on the board to distinct origins whose
    /// total cost does not exceed the given budget.
    /// Returns `None` if there are more than `limit` of them.
    pub(super) fn assignments_within(&self, budget: i32, limit: usize) -> Option<Vec<Assignment>> {
        let mut result = vec![];
        let mut files = ArrayVec::new();
        let min_extras: Option<i32> = (0..self.assigned.len()).map(|i| self.min_extra(i)).sum();
        if let Some(min_extras) = min_extras {
            let total = self.unassigned.iter().sum::<i32>() + min_extras;
            if !self.enumerate(budget, limit, 0, total, &mut files, &mut result) {
                return None;
            }
        }
        Some(result)
    }

    /// The minimum extra cost of assigning the `i`-th pawn to some origin.
    /// Returns `None` if this pawn cannot be assigned to any origin.
    fn min_extra(&self, i: usize) -> Option<i32> {
        (0..NUM_FILES)
            .filter_map(|f| self.assigned[i][f].map(|c| c - self.unassigned[f]))
            .min()
    }

    /// Extends the partial assignment `files` in all possible ways, pushing the
    /// complete ones to `result`. Here, `total` is a lower bound on the cost of
    /// any extension, where the remaining pawns contribute with their minimum
    /// extra cost.
    /// Returns `false` iff the limit was exceeded.
    fn enumerate(
        &self,
        budget: i32,
        limit: usize,
        used: usize,
        total: i32,
        files: &mut ArrayVec<usize, NUM_FILES>,
        result: &mut Vec<Assignment>,
    ) -> bool {
        if total > budget {
            return true;
        }
        let i = files.len();
        if i == self.assigned.len() {
            if result.len() >= limit {
                return false;
            }
            let mut costs = self.unassigned;
            let mut stayers = EMPTY;
            for (j, &f) in files.iter().enumerate() {
                costs[f] = self.assigned[j][f].unwrap();
                if self.squares[j].get_file().to_index() == f {
                    stayers |= BitBoard::from_square(self.squares[j]);
                }
            }
            result.push(Assignment {
                files: files.clone(),
                costs,
                stayers,
            });
            return true;
        }
        let min_extra = self.min_extra(i).unwrap_or(0);
        for f in (0..NUM_FILES).filter(|f| used & (1 << f) == 0) {
            if let Some(c) = self.assigned[i][f] {
                files.push(f);
                let new_total = total + c - self.unassigned[f] - min_extra;
                let ok = self.enumerate(budget, limit, used | (1 << f), new_total, files, result);
                files.pop();
                if !ok {
                    return false;
                }
            }
        }
        true
    }

    /// The minimum, over all assignments of the pawns on the board to distinct
    /// origins, of the total cost of all origins; and, for every file, the
    /// analogous minimum excluding the contribution of the origin on that file.
    /// Returns `None` if there is no valid assignment.
    fn min_totals(&self) -> Option<(i32, [i32; NUM_FILES])> {
        const NB_MASKS: usize = 1 << NUM_FILES;
        const INFINITY: i32 = i32::MAX / 2;

        // dp[mask][k] is the minimum extra cost (with respect to all origins being
        // unassigned) of assigning the first `popcnt(mask)` pawns to the origins in
        // `mask`, excluding the origin on file `k` (none if `k = NUM_FILES`)
        let mut dp = [[INFINITY; NUM_FILES + 1]; NB_MASKS];
        dp[0] = [0; NUM_FILES + 1];
        for mask in 0..NB_MASKS {
            let i = mask.count_ones() as usize;
            if i >= self.assigned.len() || dp[mask][NUM_FILES] == INFINITY {
                continue;
            }
            let current = dp[mask];
            for f in (0..NUM_FILES).filter(|f| mask & (1 << f) == 0) {
                if let Some(c) = self.assigned[i][f] {
                    let mut extra = [c - self.unassigned[f]; NUM_FILES + 1];
                    extra[f] = 0;
                    let new = &mut dp[mask | (1 << f)];
                    for k in 0..=NUM_FILES {
                        new[k] = new[k].min(current[k] + extra[k]);
                    }
                }
            }
        }

        let mut min_extra = [INFINITY; NUM_FILES + 1];
        for mask in (0..NB_MASKS).filter(|m| m.count_ones() as usize == self.assigned.len()) {
            for (min_extra, &extra) in min_extra.iter_mut().zip(&dp[mask]) {
                *min_extra = extra.min(*min_extra);
            }
        }
        if min_extra[NUM_FILES] == INFINITY {
            return None;
        }

        let base: i32 = self.unassigned.iter().sum();
        Some((
            base + min_extra[NUM_FILES],
            core::array::from_fn(|f| base - self.unassigned[f] + min_extra[f]),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze, RetractableBoard};

    fn min_pawn_captures(fen: &str, color: Color) -> Option<i32> {
        let board = RetractableBoard::from_fen(fen).expect("Valid Position");
        let analysis = analyze(&board);
        PawnCosts::new(&analysis, color)
            .min_totals()
            .map(|(total, _)| total)
    }

    #[test]
    fn test_min_pawn_captures() {
        [
            (
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq -",
                Color::White,
                0,
            ),
            // a doubled pawn requires one capture
            ("4k3/8/8/8/8/4P3/4P3/4K3 w - -", Color::White, 1),
            // pawns on C..H plus two more on E: 2 + 2 + 2 + 1
            ("4k3/8/8/2PPPPPP/4P3/4P3/8/4K3 w - -", Color::White, 7),
            // the same structure for Black
            ("4k3/8/4p3/4p3/2pppppp/8/8/4K3 w - -", Color::Black, 7),
            // the pawns of the other color do not matter
            ("4k3/8/8/2PPPPPP/4P3/4P3/8/4K3 w - -", Color::Black, 0),
            // a pawn on its 3rd rank cannot come from two files away
            ("4k3/8/8/8/8/2PPPPPP/4P3/4K3 w - -", Color::White, 3),
            // all 15 captures in this position were made by pawns
            (
                "8/2PPPPpP/3PppK1/4pP1p/4p1k1/5p1P/8/8 b - -",
                Color::White,
                8,
            ),
            (
                "8/2PPPPpP/3PppK1/4pP1p/4p1k1/5p1P/8/8 b - -",
                Color::Black,
                7,
            ),
        ]
        .iter()
        .for_each(|(fen, color, expected)| {
            assert_eq!(min_pawn_captures(fen, *color), Some(*expected), "{}", fen);
        })
    }
}
