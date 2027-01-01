//! What the radio still does when the program ends.

use ratatui::Frame;
use ratatui::text::Line;

use super::review;
use crate::app::{App, McpState};
use crate::radio_task::ending::Stage;

/// Draw why the program has not ended yet, over the whole screen.
pub(crate) fn render(app: &App, stage: Stage, frame: &mut Frame<'_>) {
    let mut lines = match (stage, &app.mcp) {
        (Stage::Programming, McpState::Reading { .. }) => vec![
            "The reading of the memory ends after this page.",
            "The radio then leaves programming mode, which takes some seconds.",
        ],
        (Stage::Programming, _) => vec![
            "The radio still changes its memory.",
            "That takes seconds by USB, and can take minutes by Bluetooth.",
        ],
        _ if !app.connected => {
            vec!["The connection to the radio is lost, and the search for it ends."]
        }
        (Stage::Kiss, _) => {
            vec!["APRS ends: the radio leaves KISS mode and takes commands again."]
        }
        (Stage::Commands, _) => {
            vec!["The radio stops its reports, and the connection is closed."]
        }
    };
    let limit = if stage == Stage::Programming {
        lines.push("Leave the radio switched on. It shows PROG MCP and then starts again.");
        "If it hears nothing of the radio for ten minutes, it ends without it."
    } else {
        "If it hears nothing of the radio for a minute, it ends without it."
    };
    lines.extend(["", "The program then ends by itself.", limit]);
    review::panel(
        frame,
        frame.area(),
        " The program ends ",
        " Please wait ",
        lines.into_iter().map(Line::from).collect(),
    );
}
