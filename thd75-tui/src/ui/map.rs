//! The map of stations and of the own radio, with north at the top. It uses no
//! network, and the positions leave the program only on this screen.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::Line;
use ratatui::widgets::canvas::{Canvas, Points};
use ratatui::widgets::{Block, Paragraph};

use nmea_codec::Position;

use crate::app::{App, MainView};
use crate::position::range;

/// How many kilometers `target` lies to the east and to the north.
fn east_north(origin: Position, target: Position) -> (f64, f64) {
    let km = origin.distance_km(target);
    let heading = origin.bearing_degrees(target).unwrap_or(0.0);
    let (east, north) = heading.to_radians().sin_cos();
    (km * east, km * north)
}

pub(super) fn render(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let positions = &app.positions;
    let local = positions.local.front();
    let Some(origin) = local.or_else(|| positions.stations.front()) else {
        frame.render_widget(
            Paragraph::new(" Waiting for GPS or APRS positions. Press z to return.")
                .block(Block::bordered().title(" Position map ")),
            area,
        );
        return;
    };
    let [chart, log] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(area);
    let reference = origin.position;
    let name = origin.source.as_ref().map_or_else(
        || {
            if positions.fresh().is_some() {
                "GPS".to_owned()
            } else {
                "last GPS".to_owned()
            }
        },
        ToString::to_string,
    );
    let selected = app.aprs_stations.get(app.aprs_station_index);
    let stations = app
        .aprs_stations
        .iter()
        .filter_map(|station| {
            Some((
                east_north(reference, station.position()?),
                station.address(),
            ))
        })
        .collect::<Vec<_>>();
    let trail = positions
        .local
        .iter()
        .chain(&positions.stations)
        .map(|sample| east_north(reference, sample.position))
        .collect::<Vec<_>>();
    let radius = stations
        .iter()
        .map(|(xy, _)| xy)
        .chain(&trail)
        .fold(0.1_f64, |largest, (x, y)| largest.max(x.hypot(*y)))
        * 1.2;
    let aspect = f64::from(chart.width.saturating_sub(2).max(1))
        / (2.0 * f64::from(chart.height.saturating_sub(2).max(1)));
    let horizontal = radius * aspect.max(1.0);
    let vertical = radius / aspect.min(1.0);
    let title = format!(" N up   {horizontal:.1} km E/W   [z] Back ");
    let canvas = Canvas::default()
        .block(Block::bordered().title(title))
        .x_bounds([-horizontal, horizontal])
        .y_bounds([-vertical, vertical])
        .paint(|ctx| {
            ctx.draw(&Points {
                coords: &trail,
                color: Color::DarkGray,
            });
            for &((x, y), call) in stations.iter().rev() {
                ctx.print(x, y, Line::styled(call.to_string(), Color::Cyan));
            }
            ctx.print(0.0, 0.0, Line::styled(format!("+ {name}"), Color::Green));
            if let Some(station) = selected
                && let Some(position) = station.position()
            {
                let (x, y) = east_north(reference, position);
                ctx.print(
                    x,
                    y,
                    Line::styled(format!("*{}", station.address()), Color::Yellow),
                );
            }
        });
    frame.render_widget(canvas, chart);
    history(app, frame, log, reference, &name);
}

fn history(app: &App, frame: &mut Frame<'_>, log: Rect, reference: Position, name: &str) {
    let positions = &app.positions;
    let selected = app.aprs_stations.get(app.aprs_station_index);
    let mut lines = vec![
        Line::styled(format!("From {name}"), Color::Green),
        Line::from(reference.to_string()),
    ];
    if let Some(station) = selected
        && let Some(position) = station.position()
    {
        lines.push(Line::styled(
            format!("{}  [j/k]", station.address()),
            Color::Yellow,
        ));
        lines.push(Line::from(range(reference, position)));
        lines.push(Line::from(position.to_string()));
    }
    let (history, label) = if app.main_view == MainView::Gps {
        (&positions.local, "GPS track")
    } else {
        (&positions.stations, "APRS history")
    };
    let offset = app.history_offset.min(history.len().saturating_sub(1));
    lines.push(Line::styled(
        format!(
            "{label}  {}/{}  PgUp/Dn",
            (offset + 1).min(history.len()),
            history.len()
        ),
        Color::Cyan,
    ));
    for sample in history.iter().skip(offset).take(usize::from(log.height)) {
        let call = sample
            .source
            .as_ref()
            .map_or_else(|| "GPS".to_owned(), ToString::to_string);
        lines.push(Line::from(format!(
            "{call}  {}s ago",
            sample.received.elapsed().as_secs()
        )));
        lines.push(Line::from(sample.position.to_string()));
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Positions ")),
        log,
    );
}
