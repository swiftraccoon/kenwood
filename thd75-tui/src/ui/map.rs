//! North-up local range map. Only the on-screen projection uses coordinates.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::Line;
use ratatui::widgets::canvas::{Canvas, Points};
use ratatui::widgets::{Block, Paragraph};

use crate::app::{App, MainView};
use crate::position::Point;

fn east_north(origin: Point, target: Point) -> (f64, f64) {
    let (km, heading) = origin.range(target);
    let radians = heading.unwrap_or(0.0).to_radians();
    (km * radians.sin(), km * radians.cos())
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
    let reference = origin.point;
    let name = origin.source.as_deref().unwrap_or_else(|| {
        if positions.fresh().is_some() {
            "GPS"
        } else {
            "last GPS"
        }
    });
    let selected = app.aprs_stations.get(app.aprs_station_index);
    let stations = app
        .aprs_stations
        .iter()
        .filter_map(|station| {
            Some((
                east_north(reference, Point::station(station)?),
                station.callsign.as_str(),
            ))
        })
        .collect::<Vec<_>>();
    let trail = positions
        .local
        .iter()
        .chain(&positions.stations)
        .map(|sample| east_north(reference, sample.point))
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
                ctx.print(x, y, Line::styled(call.to_owned(), Color::Cyan));
            }
            ctx.print(0.0, 0.0, Line::styled(format!("+ {name}"), Color::Green));
            if let Some(station) = selected
                && let Some(point) = Point::station(station)
            {
                let (x, y) = east_north(reference, point);
                ctx.print(
                    x,
                    y,
                    Line::styled(format!("*{}", station.callsign), Color::Yellow),
                );
            }
        });
    frame.render_widget(canvas, chart);
    history(app, frame, log, reference, name);
}

fn history(app: &App, frame: &mut Frame<'_>, log: Rect, reference: Point, name: &str) {
    let positions = &app.positions;
    let selected = app.aprs_stations.get(app.aprs_station_index);
    let mut lines = vec![
        Line::styled(format!("From {name}"), Color::Green),
        Line::from(reference.coordinates()),
    ];
    if let Some(station) = selected
        && let Some(point) = Point::station(station)
    {
        lines.push(Line::styled(
            format!("{}  [j/k]", station.callsign),
            Color::Yellow,
        ));
        lines.push(Line::from(reference.label(point)));
        lines.push(Line::from(point.coordinates()));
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
        let call = sample.source.as_deref().unwrap_or("GPS");
        lines.push(Line::from(format!(
            "{call}  {}s ago",
            sample.received.elapsed().as_secs()
        )));
        lines.push(Line::from(sample.point.coordinates()));
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Positions ")),
        log,
    );
}
