//! Pawn assignments rule.
//!
//! If a white pawn and a black pawn started on the same file, are still on it,
//! and have surpassed each other, one of them must have captured at least twice.
//! We enumerate the assignments of pawns to distinct origins (if there are not
//! too many) and discard the pairs of white and black assignments that require
//! more captures than those available.
//! If no pair is left, the position is illegal. Otherwise, we refine the origins
//! and the lower bounds on the number of captures of every pawn.

use chess::{BitBoard, Color, Square, ALL_FILES, EMPTY, NUM_FILES};

use super::{
    file_crossings::{Assignment, PawnCosts},
    Rule,
};
use crate::{analysis::Analysis, Legality::Illegal};

/// The maximum number of assignments (of each color) that we enumerate.
const MAX_ASSIGNMENTS: usize = 500;

#[derive(Debug)]
pub struct PawnAssignmentsRule {
    origins_counter: usize,
    pawn_capture_distances_counter: usize,
    nb_captures_counter: usize,
}

impl Rule for PawnAssignmentsRule {
    fn new() -> Self {
        PawnAssignmentsRule {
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
        // if there are too many assignments, we do not derive anything
        let Some(white) = ColorAssignments::new(analysis, Color::White) else {
            return false;
        };
        let Some(black) = ColorAssignments::new(analysis, Color::Black) else {
            return false;
        };

        // the assignments that do not require extra captures when paired with some
        // assignment of the other color
        let is_free = |w: &Assignment, b: &Assignment| surpassed(w, b) == EMPTY;
        let white_free: Vec<bool> = (white.assignments.iter())
            .map(|w| black.assignments.iter().any(|b| is_free(w, b)))
            .collect();
        let black_free: Vec<bool> = (black.assignments.iter())
            .map(|b| white.assignments.iter().any(|w| is_free(w, b)))
            .collect();

        let mut white_survivors = Survivors::new(&white);
        let mut black_survivors = Survivors::new(&black);
        for (w, &w_free) in white.assignments.iter().zip(&white_free) {
            if w_free {
                white_survivors.add(w, &w.costs);
            }
        }
        for (b, &b_free) in black.assignments.iter().zip(&black_free) {
            if b_free {
                black_survivors.add(b, &b.costs);
            }
        }

        for (w, &w_free) in white.assignments.iter().zip(&white_free) {
            for (b, &b_free) in black.assignments.iter().zip(&black_free) {
                // both were already added with their minimum costs
                if w_free && b_free {
                    continue;
                }
                if let Some((w_costs, b_costs)) = surviving_costs(&white, w, &black, b) {
                    white_survivors.add(w, &w_costs);
                    black_survivors.add(b, &b_costs);
                }
            }
        }

        if white_survivors.is_empty {
            analysis.result = Some(Illegal);
            return true;
        }

        let mut progress = false;
        for (color, assignments, survivors) in [
            (Color::White, &white, white_survivors),
            (Color::Black, &black, black_survivors),
        ] {
            for (i, &square) in assignments.costs.squares.iter().enumerate() {
                let origins = (0..NUM_FILES)
                    .filter(|f| survivors.files[i] & (1 << f) != 0)
                    .fold(EMPTY, |acc, f| {
                        acc | BitBoard::from_square(origin(color, f))
                    });
                progress |= analysis.update_origins(square, origins);
            }
            for (f, &min_cost) in survivors.min_costs.iter().enumerate() {
                progress |= analysis.update_captures_lower_bound(origin(color, f), min_cost);
            }
        }
        progress
    }
}

/// The information gathered from the surviving assignments of a color.
struct Survivors {
    is_empty: bool,

    /// `files[i]` is a mask of the possible origin files of the `i`-th pawn.
    files: Vec<u8>,

    /// The minimum cost of every pawn origin.
    min_costs: [i32; NUM_FILES],
}

impl Survivors {
    fn new(assignments: &ColorAssignments) -> Self {
        Survivors {
            is_empty: true,
            files: vec![0; assignments.costs.squares.len()],
            min_costs: [i32::MAX; NUM_FILES],
        }
    }

    fn add(&mut self, assignment: &Assignment, costs: &[i32; NUM_FILES]) {
        self.is_empty = false;
        for (files, &f) in self.files.iter_mut().zip(&assignment.files) {
            *files |= 1 << f;
        }
        for (min_cost, &cost) in self.min_costs.iter_mut().zip(costs) {
            *min_cost = cost.min(*min_cost);
        }
    }
}

/// The square where the pawn of the given color and file index started.
fn origin(color: Color, file: usize) -> Square {
    Square::make_square(color.to_second_rank(), ALL_FILES[file])
}

/// The assignments within budget of a color.
struct ColorAssignments {
    costs: PawnCosts,
    assignments: Vec<Assignment>,
    budget: i32,
}

impl ColorAssignments {
    /// Returns `None` if there are too many assignments.
    fn new(analysis: &Analysis, color: Color) -> Option<Self> {
        let nb_missing_opponents = 16 - analysis.board.color_combined(!color).popcnt() as i32;
        let officers_lb: i32 = ALL_FILES
            .iter()
            .map(|&file| {
                analysis.nb_captures_lower_bound(Square::make_square(color.to_my_backrank(), file))
            })
            .sum();
        let budget = nb_missing_opponents - officers_lb;
        let costs = PawnCosts::new(analysis, color);
        let assignments = costs.assignments_within(budget, MAX_ASSIGNMENTS)?;
        Some(ColorAssignments {
            costs,
            assignments,
            budget,
        })
    }
}

/// The black pawns that were surpassed by a white pawn on their same file, when
/// both started the game on that file, under the given pair of assignments.
fn surpassed(white: &Assignment, black: &Assignment) -> BitBoard {
    let below_white = (1..8).fold(EMPTY, |acc, i| acc | BitBoard(white.stayers.0 >> (8 * i)));
    below_white & black.stayers
}

/// If the given pair of assignments can be made compatible within budget,
/// returns, for every origin of each color, its minimum cost over all the
/// (within budget) ways of accounting for the extra captures required by
/// surpassed pawns.
fn surviving_costs(
    white: &ColorAssignments,
    w: &Assignment,
    black: &ColorAssignments,
    b: &Assignment,
) -> Option<([i32; NUM_FILES], [i32; NUM_FILES])> {
    // files with surpassed pawns: one of them must have captured at least twice
    let conflicts: Vec<usize> = surpassed(w, b)
        .into_iter()
        .map(|square| square.get_file().to_index())
        .collect();

    // try all the ways of resolving the conflicts
    let mut result: Option<([i32; NUM_FILES], [i32; NUM_FILES])> = None;
    for choice in 0..(1usize << conflicts.len()) {
        let mut w_costs = w.costs;
        let mut b_costs = b.costs;
        for (j, &f) in conflicts.iter().enumerate() {
            if choice & (1 << j) == 0 {
                w_costs[f] = w_costs[f].max(2);
            } else {
                b_costs[f] = b_costs[f].max(2);
            }
        }
        if w_costs.iter().sum::<i32>() > white.budget || b_costs.iter().sum::<i32>() > black.budget
        {
            continue;
        }
        result = Some(match result {
            None => (w_costs, b_costs),
            Some((w_min, b_min)) => (
                core::array::from_fn(|f| w_min[f].min(w_costs[f])),
                core::array::from_fn(|f| b_min[f].min(b_costs[f])),
            ),
        });
    }
    result
}
