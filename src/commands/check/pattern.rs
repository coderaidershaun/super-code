//! Provides the packet pattern decision, to support policy review so that changes
//! of approach stay with the packet and its earlier choices.

use std::path::Path;

use super::{PacketPlace, refused};
use crate::commands::{orchestration, stdout::print_to_stdout};
use crate::config::policy;
use crate::error::Error;

pub(super) fn pattern_name(text: &str) -> Result<String, String> {
    if crate::config::is_purpose_name(text) {
        return Ok(text.to_owned());
    }
    Err("a pattern is lowercase words joined by hyphens, such as fan-out".to_owned())
}

pub(super) fn record_pattern(
    place: &PacketPlace,
    pattern: &str,
    adds: &[String],
    step: u32,
    reason: &str,
) -> Result<(), Error> {
    place.refuse_unless_working()?;
    place.refuse_unless_orchestrator()?;
    let reason = orchestration::short_reason(reason).map_err(refused)?;
    let project = place.store.folder().parent().unwrap_or(Path::new("."));
    let steps = policy::choose_steps(&policy::text(project));
    let Some((_, text)) = steps.iter().find(|(number, _)| *number == step) else {
        let known: Vec<String> = steps.iter().map(|(number, _)| number.to_string()).collect();
        return Err(refused(match known.is_empty() {
            true => format!(
                "{} numbers no step under `{}`, so no step can be named",
                policy::FILE,
                policy::CHOOSE
            ),
            false => format!(
                "step {step} is not a step of `{}` in {}; its steps are {}",
                policy::CHOOSE,
                policy::FILE,
                known.join(", ")
            ),
        }));
    };
    let chosen = orchestration::Chosen {
        pattern,
        adds,
        step,
        step_text: text,
        reason: &reason,
    };
    let _lock = place.packet.lock_current(&place.store)?;
    orchestration::record_pattern(&place.store, &place.packet, &chosen)?;
    let mut tag = pattern.to_owned();
    for add in adds {
        tag.push_str(&format!("+{add}"));
    }
    print_to_stdout(&format!("pattern {tag} recorded\n"))
}
