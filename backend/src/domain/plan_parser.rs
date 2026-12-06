use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedPlanExercise {
    pub name: String,
    pub target_sets: i32,
    pub rep_min: i32,
    pub rep_max: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedPlanDay {
    pub name: String,
    pub exercises: Vec<ParsedPlanExercise>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedPlan {
    pub plan_name: String,
    pub days: Vec<ParsedPlanDay>,
}

/// Parses the minimal plain-text workout split format shared with iOS `PlanTextParser`:
///
/// ```text
/// Full Body Split
///
/// DAY A
/// Barbell Squat (4x6-10)
/// Incline Chest Press Machine (4x8-12)
///
/// DAY B
/// Romanian Deadlift (3x6-10)
/// ```
pub fn parse_plan_text(raw: &str) -> Result<ParsedPlan, String> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if lines.is_empty() {
        return Err("Plan text cannot be empty".to_string());
    }

    let mut idx = 0usize;
    let mut plan_name = "Custom Split".to_string();

    if lines.len() >= 2 && !has_prescription(lines[0]) && !looks_like_day_header(lines[0]) {
        plan_name = lines[0].to_string();
        idx = 1;
    }

    let mut days: Vec<ParsedPlanDay> = Vec::new();
    let mut current_day_name: Option<String> = None;
    let mut current_exercises: Vec<ParsedPlanExercise> = Vec::new();

    while idx < lines.len() {
        let line = lines[idx];
        if let Some(rx) = parse_prescription_line(line) {
            if current_day_name.is_none() {
                current_day_name = Some("DAY 1".to_string());
            }
            current_exercises.push(rx);
        } else {
            if let Some(existing_day) = current_day_name.take()
                && !current_exercises.is_empty()
            {
                days.push(ParsedPlanDay {
                    name: existing_day,
                    exercises: std::mem::take(&mut current_exercises),
                });
            }
            current_day_name = Some(line.to_string());
        }
        idx += 1;
    }

    if let Some(existing_day) = current_day_name
        && !current_exercises.is_empty()
    {
        days.push(ParsedPlanDay {
            name: existing_day,
            exercises: current_exercises,
        });
    }

    if days.is_empty() {
        return Err(
            "No valid exercises found. Use lines like `Barbell Squat (4x6-10)` under a day header."
                .to_string(),
        );
    }

    Ok(ParsedPlan { plan_name, days })
}

fn looks_like_day_header(line: &str) -> bool {
    line.to_ascii_lowercase().starts_with("day ")
}

fn has_prescription(line: &str) -> bool {
    parse_prescription_line(line).is_some()
}

pub fn parse_prescription_line(line: &str) -> Option<ParsedPlanExercise> {
    if !line.ends_with(')') {
        return None;
    }
    let open_idx = line.rfind('(')?;
    let name = line[..open_idx].trim();
    if name.is_empty() {
        return None;
    }

    let inner = line[open_idx + 1..line.len() - 1]
        .trim()
        .to_ascii_lowercase()
        .replace('×', "x");

    let (sets_raw, reps_raw) = inner.split_once('x')?;
    let target_sets = sets_raw.trim().parse::<i32>().ok()?;
    if target_sets <= 0 {
        return None;
    }

    let reps_trimmed = reps_raw.trim();
    if let Some((min_raw, max_raw)) = reps_trimmed.split_once('-') {
        let rep_min = min_raw.trim().parse::<i32>().ok()?;
        let rep_max = max_raw.trim().parse::<i32>().ok()?;
        if rep_min <= 0 || rep_max < rep_min {
            return None;
        }
        Some(ParsedPlanExercise {
            name: name.to_string(),
            target_sets,
            rep_min,
            rep_max,
        })
    } else {
        let exact = reps_trimmed.parse::<i32>().ok()?;
        if exact <= 0 {
            return None;
        }
        Some(ParsedPlanExercise {
            name: name.to_string(),
            target_sets,
            rep_min: exact,
            rep_max: exact,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_day_split_with_title() {
        let raw = r#"
Full Body Split

DAY A
Barbell Squat (4x6-10)
Incline Chest Press Machine (4×8-12)
Face Pull (2x15)

DAY B
Romanian Deadlift (3x6-10)
Seated Cable Row (4x8-12)
"#;

        let parsed = parse_plan_text(raw).expect("valid plan");
        assert_eq!(parsed.plan_name, "Full Body Split");
        assert_eq!(parsed.days.len(), 2);
        assert_eq!(parsed.days[0].name, "DAY A");
        assert_eq!(parsed.days[0].exercises.len(), 3);
        assert_eq!(
            parsed.days[0].exercises[1],
            ParsedPlanExercise {
                name: "Incline Chest Press Machine".to_string(),
                target_sets: 4,
                rep_min: 8,
                rep_max: 12,
            }
        );
        assert_eq!(parsed.days[0].exercises[2].rep_min, 15);
        assert_eq!(parsed.days[0].exercises[2].rep_max, 15);
        assert_eq!(parsed.days[1].name, "DAY B");
    }

    #[test]
    fn parses_day_header_without_plan_title() {
        let raw = "DAY A\nLat Pulldown (4x8-12)";
        let parsed = parse_plan_text(raw).expect("valid plan");
        assert_eq!(parsed.plan_name, "Custom Split");
        assert_eq!(parsed.days.len(), 1);
        assert_eq!(parsed.days[0].name, "DAY A");
    }

    #[test]
    fn rejects_empty_or_invalid_plan() {
        assert!(parse_plan_text("   \n\n ").is_err());
        assert!(parse_plan_text("DAY A\nJust a note with no sets").is_err());
        assert!(parse_prescription_line("Bench Press (4x12-8)").is_none());
        assert!(parse_prescription_line("Bench Press (0x8-12)").is_none());
    }
}
