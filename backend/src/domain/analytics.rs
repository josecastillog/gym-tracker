use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::models::{PlanDay, PrescribedExercise, SetEntry, WeightUnit, WorkoutSession};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProgressionStatus {
    IncreaseWeight,
    AddReps,
    HoldOrDeload,
    Unlogged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseSessionPoint {
    pub session_id: Uuid,
    pub session_title: String,
    pub started_at: DateTime<Utc>,
    pub working_set_count: usize,
    pub best_weight: f64,
    pub unit: WeightUnit,
    pub reps_per_set: Vec<i32>,
    pub best_e1rm_lb: f64,
    pub total_volume_lb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseProgressReport {
    pub exercise_id: Uuid,
    pub exercise_name: String,
    pub sessions: Vec<ExerciseSessionPoint>,
    pub latest_e1rm_lb: Option<f64>,
    pub best_e1rm_lb: Option<f64>,
    pub e1rm_delta_lb: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressionRecommendation {
    pub exercise_id: Uuid,
    pub exercise_name: String,
    pub prescription: String,
    pub status: ProgressionStatus,
    pub reason: String,
    pub last_session_summary: Option<String>,
    pub last_logged_at: Option<DateTime<Utc>>,
}

/// Epley estimated 1RM formula (normalized to lb for cross-session comparisons).
/// Returns 0.0 when reps == 0 or weight <= 0.
pub fn epley_e1rm_lb(weight: f64, unit: WeightUnit, reps: i32) -> f64 {
    if weight <= 0.0 || reps <= 0 {
        return 0.0;
    }
    let lb = unit.to_lb(weight);
    if reps == 1 {
        return round1(lb);
    }
    round1(lb * (1.0 + (reps as f64) / 30.0))
}

pub fn working_sets(sets: &[SetEntry], exercise_id: Uuid) -> Vec<&SetEntry> {
    let mut matched: Vec<&SetEntry> = sets
        .iter()
        .filter(|s| s.exercise_id == exercise_id && !s.is_warmup && s.reps > 0)
        .collect();
    matched.sort_by_key(|s| s.set_number);
    matched
}

pub fn build_exercise_progress(
    exercise_id: Uuid,
    exercise_name: String,
    sessions: &[WorkoutSession],
) -> ExerciseProgressReport {
    let mut points: Vec<ExerciseSessionPoint> = sessions
        .iter()
        .filter_map(|session| {
            let working = working_sets(&session.sets, exercise_id);
            if working.is_empty() {
                return None;
            }
            let first = working[0];
            let best_weight = working.iter().map(|s| s.weight).fold(0.0_f64, f64::max);
            let best_e1rm_lb = working
                .iter()
                .map(|s| epley_e1rm_lb(s.weight, s.unit, s.reps))
                .fold(0.0_f64, f64::max);
            let total_volume_lb = round1(
                working
                    .iter()
                    .map(|s| s.unit.to_lb(s.weight) * (s.reps as f64))
                    .sum(),
            );
            let reps_per_set = working.iter().map(|s| s.reps).collect();

            Some(ExerciseSessionPoint {
                session_id: session.id,
                session_title: session.title.clone(),
                started_at: session.started_at,
                working_set_count: working.len(),
                best_weight,
                unit: first.unit,
                reps_per_set,
                best_e1rm_lb,
                total_volume_lb,
            })
        })
        .collect();

    // Sort chronologically ascending for trend calculations
    points.sort_by_key(|p| p.started_at);

    let latest_e1rm_lb = points.last().map(|p| p.best_e1rm_lb);
    let best_e1rm_lb = points.iter().map(|p| p.best_e1rm_lb).reduce(f64::max);
    let e1rm_delta_lb = if points.len() >= 2 {
        Some(round1(
            points[points.len() - 1].best_e1rm_lb - points[0].best_e1rm_lb,
        ))
    } else {
        None
    };

    ExerciseProgressReport {
        exercise_id,
        exercise_name,
        sessions: points,
        latest_e1rm_lb,
        best_e1rm_lb,
        e1rm_delta_lb,
    }
}

pub fn evaluate_prescription(
    prescribed: &PrescribedExercise,
    sessions_desc: &[WorkoutSession],
) -> ProgressionRecommendation {
    let prescription = if prescribed.target_rep_min == prescribed.target_rep_max {
        format!("{}x{}", prescribed.target_sets, prescribed.target_rep_min)
    } else {
        format!(
            "{}x{}-{}",
            prescribed.target_sets, prescribed.target_rep_min, prescribed.target_rep_max
        )
    };

    let latest = sessions_desc.iter().find_map(|session| {
        let working = working_sets(&session.sets, prescribed.exercise.id);
        if working.is_empty() {
            None
        } else {
            Some((session, working))
        }
    });

    let Some((session, working)) = latest else {
        return ProgressionRecommendation {
            exercise_id: prescribed.exercise.id,
            exercise_name: prescribed.exercise.name.clone(),
            prescription,
            status: ProgressionStatus::Unlogged,
            reason: "No completed working sets logged yet.".to_string(),
            last_session_summary: None,
            last_logged_at: None,
        };
    };

    let first = working[0];
    let weight_str = format_weight(first.weight);
    let reps_str = working
        .iter()
        .map(|s| s.reps.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let last_summary = format!("{} {} · {}", weight_str, first.unit.as_str(), reps_str);

    let all_hit_ceiling = working.len() as i32 >= prescribed.target_sets
        && working.iter().all(|s| s.reps >= prescribed.target_rep_max);
    let any_in_range = working.iter().any(|s| s.reps >= prescribed.target_rep_min);

    let (status, reason) = if all_hit_ceiling {
        (
            ProgressionStatus::IncreaseWeight,
            format!(
                "Hit {}x{}+ — increase load next session.",
                prescribed.target_sets, prescribed.target_rep_max
            ),
        )
    } else if any_in_range {
        (
            ProgressionStatus::AddReps,
            format!(
                "Keep weight and build toward {} reps across all {} sets.",
                prescribed.target_rep_max, prescribed.target_sets
            ),
        )
    } else {
        (
            ProgressionStatus::HoldOrDeload,
            format!(
                "All sets fell below {} reps — hold weight or consider a light deload.",
                prescribed.target_rep_min
            ),
        )
    };

    ProgressionRecommendation {
        exercise_id: prescribed.exercise.id,
        exercise_name: prescribed.exercise.name.clone(),
        prescription,
        status,
        reason,
        last_session_summary: Some(last_summary),
        last_logged_at: Some(session.started_at),
    }
}

pub fn evaluate_plan_day(
    day: &PlanDay,
    sessions_desc: &[WorkoutSession],
) -> Vec<ProgressionRecommendation> {
    let mut exercises = day.exercises.clone();
    exercises.sort_by_key(|e| e.sort_order);
    exercises
        .iter()
        .map(|rx| evaluate_prescription(rx, sessions_desc))
        .collect()
}

fn format_weight(weight: f64) -> String {
    if (weight.fract()).abs() < f64::EPSILON {
        format!("{}", weight as i64)
    } else {
        format!("{weight:.1}")
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::Exercise;

    fn sample_exercise() -> Exercise {
        Exercise {
            id: Uuid::new_v4(),
            owner_user_id: None,
            name: "Incline Chest Press Machine".to_string(),
            muscle_group: "Chest".to_string(),
            equipment: Some("Machine".to_string()),
            default_unit: WeightUnit::Lb,
            notes: None,
        }
    }

    fn make_session(ex: &Exercise, weight: f64, reps: &[i32]) -> WorkoutSession {
        let session_id = Uuid::new_v4();
        let now = Utc::now();
        let sets = reps
            .iter()
            .enumerate()
            .map(|(i, r)| SetEntry {
                id: Uuid::new_v4(),
                session_id,
                exercise_id: ex.id,
                exercise_name: ex.name.clone(),
                plan_day_exercise_id: None,
                set_number: (i + 1) as i32,
                weight,
                unit: WeightUnit::Lb,
                reps: *r,
                rir: None,
                is_warmup: false,
                notes: None,
                logged_at: now,
            })
            .collect();

        WorkoutSession {
            id: session_id,
            user_id: Uuid::new_v4(),
            plan_day_id: None,
            title: "DAY A".to_string(),
            started_at: now,
            completed_at: Some(now),
            bodyweight: None,
            bodyweight_unit: WeightUnit::Lb,
            notes: None,
            sets,
        }
    }

    #[test]
    fn computes_epley_e1rm() {
        assert_eq!(epley_e1rm_lb(100.0, WeightUnit::Lb, 1), 100.0);
        assert_eq!(epley_e1rm_lb(100.0, WeightUnit::Lb, 10), 133.3);
        assert_eq!(epley_e1rm_lb(100.0, WeightUnit::Lb, 0), 0.0);
    }

    #[test]
    fn evaluates_double_progression_states() {
        let ex = sample_exercise();
        let rx = PrescribedExercise {
            id: Uuid::new_v4(),
            exercise: ex.clone(),
            sort_order: 1,
            target_sets: 4,
            target_rep_min: 8,
            target_rep_max: 12,
            target_rir: None,
            notes: None,
        };

        assert_eq!(
            evaluate_prescription(&rx, &[]).status,
            ProgressionStatus::Unlogged
        );

        let ready = make_session(&ex, 100.0, &[12, 12, 12, 12]);
        assert_eq!(
            evaluate_prescription(&rx, &[ready]).status,
            ProgressionStatus::IncreaseWeight
        );

        let building = make_session(&ex, 100.0, &[12, 11, 10, 8]);
        assert_eq!(
            evaluate_prescription(&rx, &[building]).status,
            ProgressionStatus::AddReps
        );

        let heavy = make_session(&ex, 120.0, &[6, 6, 5, 5]);
        assert_eq!(
            evaluate_prescription(&rx, &[heavy]).status,
            ProgressionStatus::HoldOrDeload
        );
    }
}
