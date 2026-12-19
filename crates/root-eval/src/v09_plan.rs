//! Sprint 001 comparison plan for the v0.9 study.
//!
//! [`v09_comparison_plan`] is a pure function of task ids, a repetition count,
//! and a seed. It pins the four study conditions and returns one slot per
//! `(task, condition, repetition)`, ordered by [`crate::generate_schedule`].
//! The same inputs always yield the same slots. The seed changes execution
//! order only. [`run_v09_simulated_validation`] checks that plan offline: it
//! executes only `simulated` slots and does not run `bare`, `instructions`,
//! or `root`. This module does not read the clock, the environment, or the
//! filesystem, and it does not run an agent.

use serde::{Deserialize, Serialize};

use crate::schedule::{generate_schedule, ScheduleError, ScheduleSpec, ScheduleTaskRef};

/// Study conditions, in the declaration order the scheduler rotates.
pub const V09_CONDITIONS: [&str; 4] = ["bare", "instructions", "root", "simulated"];

/// Default repetitions per task. Each repetition is crossed with every condition.
pub const V09_DEFAULT_REPETITIONS: u32 = 50;

/// Experiment id passed through to the scheduler. It is not part of the slot id
/// and does not change trial order.
const EXPERIMENT_ID: &str = "v09-comparison";

/// Task-record version pinned for every comparison task. The public function
/// takes task ids only; version is not an input.
const TASK_VERSION: u32 = 1;

/// One `(task, condition, repetition)` cell.
///
/// [`Self::id`] names the cell and stays the same when a different seed
/// reorders [`V09ComparisonPlan::slots`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V09TrialSlot {
    /// Stable cell id: `v09-{task_id}-{condition_id}-r{repetition}`.
    pub id: String,
    /// Task id, in the order given to [`v09_comparison_plan`].
    pub task_id: String,
    /// One of [`V09_CONDITIONS`].
    pub condition_id: String,
    /// Repetition index, `0..repetitions`.
    pub repetition: u32,
    /// 0-based index in the seeded execution order.
    pub order_index: u32,
}

/// Seeded v0.9 comparison trials, in execution order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V09ComparisonPlan {
    /// Repetition count requested for every task.
    pub repetitions: u32,
    /// Order seed passed to the scheduler.
    pub seed: u64,
    /// One slot per `(task, condition, repetition)`, in `order_index` order.
    pub slots: Vec<V09TrialSlot>,
}

/// Build the comparison plan for `task_ids`.
///
/// `task_ids` are taken in declaration order. `repetitions` is the count per
/// task; pass [`V09_DEFAULT_REPETITIONS`] for the study default. `seed` is the
/// schedule order seed. Returns [`ScheduleError`] when the task list is empty,
/// a task id is repeated, or `repetitions` is zero.
pub fn v09_comparison_plan<S: AsRef<str>>(
    task_ids: &[S],
    repetitions: u32,
    seed: u64,
) -> Result<V09ComparisonPlan, ScheduleError> {
    let spec = ScheduleSpec {
        experiment_id: EXPERIMENT_ID.to_string(),
        tasks: task_ids
            .iter()
            .map(|task_id| ScheduleTaskRef {
                task_id: task_id.as_ref().to_string(),
                version: TASK_VERSION,
            })
            .collect(),
        conditions: V09_CONDITIONS.iter().map(|id| (*id).to_string()).collect(),
        repetitions,
        seed,
    };
    let slots = generate_schedule(&spec)?
        .into_iter()
        .map(|trial| {
            let id = format!(
                "v09-{}-{}-r{}",
                trial.task_id, trial.condition_id, trial.repetition
            );
            V09TrialSlot {
                id,
                task_id: trial.task_id,
                condition_id: trial.condition_id,
                repetition: trial.repetition,
                order_index: trial.order_index,
            }
        })
        .collect();
    Ok(V09ComparisonPlan {
        repetitions,
        seed,
        slots,
    })
}

/// Offline summary of one simulated-only pass over a comparison plan.
///
/// `not_executed` lists the live study conditions in [`V09_CONDITIONS`] order.
/// Counts come only from the plan this function built. Nothing here is timed
/// or loaded from disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V09SimulatedValidation {
    /// Slots in the comparison plan, including live conditions.
    pub planned_slots: usize,
    /// Slots whose condition is `simulated`.
    pub simulated_slots: usize,
    /// Simulated slots whose id matches the plan's assigned id.
    pub passed: usize,
    /// Simulated slots whose id does not match the plan's assigned id.
    pub failed: usize,
    /// Live conditions that were not executed: `bare`, `instructions`, `root`.
    pub not_executed: Vec<String>,
}

/// Build the comparison plan and execute only its `simulated` slots.
///
/// A simulated slot passes when its id equals the id the plan assigns for
/// that task, condition, and repetition (`v09-{task_id}-simulated-r{repetition}`).
/// `bare`, `instructions`, and `root` are counted in `planned_slots` and
/// listed in [`V09SimulatedValidation::not_executed`]. They are not executed.
///
/// This is a pure function of `task_ids`, `repetitions`, and `seed`. It does
/// not read the clock, the filesystem, or the environment, and it does not
/// start a process. Pass [`V09_DEFAULT_REPETITIONS`] for the study default.
pub fn run_v09_simulated_validation<S: AsRef<str>>(
    task_ids: &[S],
    repetitions: u32,
    seed: u64,
) -> Result<V09SimulatedValidation, ScheduleError> {
    let plan = v09_comparison_plan(task_ids, repetitions, seed)?;
    let mut simulated_slots = 0;
    let mut passed = 0;
    let mut failed = 0;
    for slot in &plan.slots {
        if slot.condition_id != "simulated" {
            continue;
        }
        simulated_slots += 1;
        let assigned = format!(
            "v09-{}-{}-r{}",
            slot.task_id, slot.condition_id, slot.repetition
        );
        if slot.id == assigned {
            passed += 1;
        } else {
            failed += 1;
        }
    }
    Ok(V09SimulatedValidation {
        planned_slots: plan.slots.len(),
        simulated_slots,
        passed,
        failed,
        not_executed: V09_CONDITIONS
            .iter()
            .copied()
            .filter(|condition| *condition != "simulated")
            .map(str::to_string)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(plan: &V09ComparisonPlan) -> Vec<(String, String, u32)> {
        let mut cells: Vec<_> = plan
            .slots
            .iter()
            .map(|slot| {
                (
                    slot.task_id.clone(),
                    slot.condition_id.clone(),
                    slot.repetition,
                )
            })
            .collect();
        cells.sort();
        cells
    }

    #[test]
    fn two_tasks_four_conditions_fifty_reps_match_the_seed() {
        let tasks = ["task-a", "task-b"];
        let repetitions = V09_DEFAULT_REPETITIONS;
        let plan = v09_comparison_plan(&tasks, repetitions, 7).expect("plan");
        assert_eq!(plan.slots.len(), 2 * V09_CONDITIONS.len() * 50);

        for condition in V09_CONDITIONS {
            let count = plan
                .slots
                .iter()
                .filter(|slot| slot.condition_id == condition)
                .count();
            assert_eq!(count, 100, "{condition}");
        }

        let mut expected = Vec::with_capacity(plan.slots.len());
        for task in tasks {
            for condition in V09_CONDITIONS {
                for repetition in 0..repetitions {
                    expected.push((task.to_string(), condition.to_string(), repetition));
                }
            }
        }
        expected.sort();
        assert_eq!(cells(&plan), expected);

        let again = v09_comparison_plan(&tasks, repetitions, 7).expect("plan");
        let ids = |plan: &V09ComparisonPlan| -> Vec<String> {
            plan.slots.iter().map(|slot| slot.id.clone()).collect()
        };
        assert_eq!(ids(&plan), ids(&again));
        assert_eq!(plan, again);

        let other = v09_comparison_plan(&tasks, repetitions, 8).expect("plan");
        assert_eq!(cells(&plan), cells(&other));
    }

    #[test]
    fn one_task_fifty_reps_validates_simulated_slots_only() {
        let summary =
            run_v09_simulated_validation(&["task-a"], V09_DEFAULT_REPETITIONS, 7).expect("summary");
        assert_eq!(summary.planned_slots, 200);
        assert_eq!(summary.simulated_slots, 50);
        assert_eq!(summary.passed, 50);
        assert_eq!(summary.failed, 0);
        assert_eq!(
            summary.not_executed,
            vec![
                "bare".to_string(),
                "instructions".to_string(),
                "root".to_string()
            ]
        );
    }

    #[test]
    fn same_seed_returns_equal_validation_summaries() {
        let tasks = ["task-a", "task-b"];
        let first =
            run_v09_simulated_validation(&tasks, V09_DEFAULT_REPETITIONS, 11).expect("first");
        let second =
            run_v09_simulated_validation(&tasks, V09_DEFAULT_REPETITIONS, 11).expect("second");
        assert_eq!(first, second);
    }
}
