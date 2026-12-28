//! Values to try for each setting.

use kenwood_tmd750::settings::{Accepts, Effect, Icon, Numbers};
use kenwood_tmd750::{Change, Setting};

/// Texts of many kinds. Each setting is tried with those that it accepts.
const TEXTS: [&str; 20] = [
    "",
    "A",
    "W1AW",
    "N0CALL-9",
    "K9ABC-15",
    "W1AW   G",
    "W1AW   A",
    "WIDE1-1",
    "WIDE1-1,WIDE2-1",
    "0123456789",
    "12345",
    "ALL,QST,CQ",
    "http://example.org/a?b=c",
    "example.org",
    "Hello, world",
    "~!@#$%^&*()_+{}|:<>?",
    " x ",
    "¡Olé",
    "Zürich, café",
    "Łódź",
];

/// Longest range of numbers of which every number is tried.
const LONGEST_FULL_RANGE: usize = 60;
/// How many numbers of a longer range are tried, more or less.
const NUMBERS_OF_A_LONG_RANGE: usize = 40;

/// Values that `setting` accepts: all of them where there are few, otherwise
/// both ends and a selection between them. A text that the panel of a real
/// radio can run as a command is left out.
pub(crate) fn values(setting: Setting) -> Vec<String> {
    let tried = match setting.accepts() {
        Accepts::Switch => owned(&["Off", "On"]),
        Accepts::Choice(choices) => choices.iter().map(str::to_owned).collect(),
        Accepts::Number(range) => numbers(range),
        Accepts::Text(text) => texts(text.longest()),
        Accepts::Ipv4Address => owned(&[
            "0.0.0.0",
            "192.168.0.1",
            "10.255.254.253",
            "255.255.255.255",
        ]),
        Accepts::SubnetMask => owned(&["255.255.255.0", "255.0.0.0", "255.255.255.252", "0.0.0.0"]),
        Accepts::Latitude => owned(&["N 00°00.00'", "S 89°59.99'", "N 35°41.97'", "-12.5"]),
        Accepts::Longitude => owned(&["E 000°00.00'", "W 179°59.99'", "E 139°46.20'", "-120.5083"]),
        Accepts::Icon => icons(),
        Accepts::TimeZone => time_zones(),
        _ => Vec::new(),
    };
    let is_tried = |change: Change| !matches!(change.effect(), Some(Effect::RunsShellCommands));
    tried
        .into_iter()
        .filter(|value| setting.to(value).is_ok_and(is_tried))
        .collect()
}

fn owned(values: &[&str]) -> Vec<String> {
    values.iter().copied().map(str::to_owned).collect()
}

fn numbers(range: Numbers) -> Vec<String> {
    let all: Vec<String> = (0..u32::MAX)
        .map(|count| range.step().mul_add(f64::from(count), range.lowest()))
        .take_while(|number| *number < range.highest() + range.step() / 2.0)
        .map(|number| format!("{number:.3}"))
        .collect();
    let stride = if all.len() > LONGEST_FULL_RANGE {
        all.len() / NUMBERS_OF_A_LONG_RANGE
    } else {
        1
    };
    let highest = all.last().cloned();
    let word = range.word().map(str::to_owned);
    let mut tried: Vec<String> = all.into_iter().step_by(stride).collect();
    tried.extend(highest);
    tried.extend(word);
    tried
}

/// The texts, and some that take all the bytes there are. `ž` takes two.
fn texts(longest: usize) -> Vec<String> {
    let full = ["A", "7", "z", "ÿ"].map(|letter| letter.repeat(longest));
    let wide = "ž".repeat(longest / 2);
    owned(&TEXTS)
        .into_iter()
        .chain(full)
        .chain([wide])
        .collect()
}

fn icons() -> Vec<String> {
    let named = Icon::ALL.iter().map(|icon| icon.name().to_owned());
    named.chain(["\\K".to_owned()]).collect()
}

/// Every quarter of an hour from 14 hours behind to 14 hours ahead.
fn time_zones() -> Vec<String> {
    (-56_i32..=56)
        .map(|quarters| {
            let sign = if quarters < 0 { '-' } else { '+' };
            let quarters = quarters.abs();
            format!("UTC{sign}{:02}:{:02}", quarters / 4, quarters % 4 * 15)
        })
        .collect()
}
