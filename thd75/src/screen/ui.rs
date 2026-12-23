//! Finds the selected row and the check boxes on a menu page.
//!
//! The colors and places are those of the firmware 1.03. The bar on the
//! selected row has a color of its own, so the pixels tell which row is
//! selected, and [`vision`](super::vision) reads what stands there.

use super::{SCREEN_HEIGHT, SCREEN_WIDTH, ScreenFrame};

/// The English names of the groups on the first page of the menu.
pub const TOP_MENU_CATEGORY_LABELS: [&str; 11] = [
    "TX/RX",
    "MEM",
    "Audio File",
    "GPS",
    "APRS",
    "Digital",
    "FM Broadcasting",
    "FM Radio",
    "SD Card",
    "microSD",
    "Configuration",
];

/// The rows of pixels that [`masked_home_bytes`] leaves out, because they
/// change without a key. Each pair is the first row and the one after the last.
pub const HOME_MASK_EXCLUDED_ROWS: [(usize, usize); 3] = [(0, 20), (31, 45), (131, 145)];
/// The S-meter, which [`masked_home_bytes`] leaves out: left, top, width and
/// height in pixels.
pub const HOME_MASK_SIGNAL_METER_RECT: (usize, usize, usize, usize) = (0, 90, 151, 11);
/// How many pixels [`masked_home_bytes`] returns.
pub const HOME_MASK_INCLUDED_PIXELS: usize = 30_019;

/// Returns the pixels of the home screen that stay the same without a key.
///
/// With these you can compare two pictures of the home screen with both bands,
/// although the clock or the S-meter differs. The result has two bytes per
/// pixel, as in the picture. This function does not check which screen `frame`
/// shows.
#[must_use]
pub fn masked_home_bytes(frame: &ScreenFrame) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HOME_MASK_INCLUDED_PIXELS * 2);
    let (left, top, width, height) = HOME_MASK_SIGNAL_METER_RECT;
    for (y, row) in frame
        .rgb565_le()
        .as_chunks::<{ SCREEN_WIDTH * 2 }>()
        .0
        .iter()
        .enumerate()
    {
        if HOME_MASK_EXCLUDED_ROWS
            .iter()
            .any(|(start, end)| (*start..*end).contains(&y))
        {
            continue;
        }
        for (x, pixel) in row.as_chunks::<2>().0.iter().enumerate() {
            if !(top..top + height).contains(&y) || !(left..left + width).contains(&x) {
                bytes.extend_from_slice(pixel);
            }
        }
    }
    bytes
}

/// Returns whether a menu page shows private data, such as a callsign or the
/// address of a Bluetooth device.
///
/// These are Menus 516, 651, 934, 935 and 946. Leave the texts of such a page
/// out of a log, also when its title was not recognized.
#[must_use]
pub const fn requires_menu_redaction(route: crate::radio::automation::GuardedDecimalRoute) -> bool {
    matches!(
        route.digits(),
        [5, 1, 6] | [6, 5, 1] | [9, 3, 4 | 5] | [9, 4, 6]
    )
}

/// The color of the bar on the selected row of a menu, as RGB565.
///
/// As RGB888 it is `(128, 208, 248)`.
pub const V103_SELECTION_RGB565: u16 = 0x869F;

/// How many pixels of a row must have this color.
///
/// The bar is almost as wide as the screen, but the text covers a part of it.
pub const V103_SELECTION_MIN_PIXELS_PER_ROW: usize = 80;

const V103_CHECKBOX_LEFT: usize = 7;
const V103_CHECKBOX_RIGHT_EXCLUSIVE: usize = 25;
const V103_FIRST_ROW_CENTER: usize = 32;
const V103_ROW_PITCH: usize = 24;
const V103_CHECKBOX_HALF_HEIGHT: usize = 9;

/// The state of a check box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckboxState {
    /// There is a red check mark in it.
    Checked,
    /// There is none.
    Unchecked,
}

/// Returns the state of the check box in one of the six rows of a list.
///
/// `visible_slot` is the row on the screen, from 0 to 5. In a list that
/// scrolls, this is not the number of the entry. The result is `None` for a
/// higher number, and if no check box is there.
#[must_use]
pub fn v103_checkbox_state(frame: &ScreenFrame, visible_slot: usize) -> Option<CheckboxState> {
    if visible_slot >= 6 {
        return None;
    }
    let center = V103_FIRST_ROW_CENTER.checked_add(V103_ROW_PITCH.checked_mul(visible_slot)?)?;
    let top = center.checked_sub(V103_CHECKBOX_HALF_HEIGHT)?;
    let bottom = center.checked_add(V103_CHECKBOX_HALF_HEIGHT)?;
    if bottom > SCREEN_HEIGHT {
        return None;
    }

    let mut red = 0_usize;
    let mut gray = 0_usize;
    for y in top..bottom {
        for x in V103_CHECKBOX_LEFT..V103_CHECKBOX_RIGHT_EXCLUSIVE {
            let pixel = frame.pixel(x, y).ok()?;
            let red5 = (pixel >> 11) & 0x1F;
            let green6 = (pixel >> 5) & 0x3F;
            let blue5 = pixel & 0x1F;
            if red5 >= 24 && green6 <= 18 && blue5 <= 8 {
                red = red.saturating_add(1);
            }
            let gray_distance = red5.abs_diff(blue5);
            let green_distance = green6.abs_diff(red5.saturating_mul(2));
            if (7..=27).contains(&red5) && gray_distance <= 3 && green_distance <= 6 {
                gray = gray.saturating_add(1);
            }
        }
    }
    if red >= 3 {
        Some(CheckboxState::Checked)
    } else if gray >= 5 {
        Some(CheckboxState::Unchecked)
    } else {
        None
    }
}

/// Returns the selected row of a list with check boxes, and the state of its
/// box.
///
/// The number is the row on the screen, from 0 to 5, as for
/// [`v103_checkbox_state`]. The result is `None` unless one row is selected and
/// has a check box.
#[must_use]
pub fn v103_selected_checkbox(frame: &ScreenFrame) -> Option<(usize, CheckboxState)> {
    let bands = v103_selection_bands(frame);
    let [band] = bands.as_slice() else {
        return None;
    };
    let mut slots = (0..6).filter(|slot| {
        let center = V103_FIRST_ROW_CENTER + V103_ROW_PITCH * slot;
        (band.top..band.bottom_exclusive).contains(&center)
    });
    let slot = slots.next()?;
    if slots.next().is_some() {
        return None;
    }
    Some((slot, v103_checkbox_state(frame, slot)?))
}

/// The bar on the selected row of a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionBand {
    top: usize,
    bottom_exclusive: usize,
}

impl SelectionBand {
    /// Returns its first row of pixels.
    #[must_use]
    pub const fn top(self) -> usize {
        self.top
    }

    /// Returns the row of pixels below it.
    #[must_use]
    pub const fn bottom_exclusive(self) -> usize {
        self.bottom_exclusive
    }

    /// Returns its height in pixels.
    #[must_use]
    pub const fn height(self) -> usize {
        self.bottom_exclusive - self.top
    }

    /// Returns whether a height on the screen is within the bar.
    ///
    /// `y` is 0 at the top of the screen and 1 at the bottom, as in
    /// [`NormalizedBounds`](super::vision::NormalizedBounds).
    #[must_use]
    pub fn contains_normalized_y(self, y: f32) -> bool {
        if !y.is_finite() || !(0.0..=1.0).contains(&y) {
            return false;
        }
        let (Ok(top), Ok(bottom_exclusive)) = (
            u16::try_from(self.top),
            u16::try_from(self.bottom_exclusive),
        ) else {
            return false;
        };
        let pixel_y = y * 180.0;
        pixel_y >= f32::from(top) && pixel_y < f32::from(bottom_exclusive)
    }
}

/// Returns the bars on the selected rows, from top to bottom.
///
/// A menu page has one. A screen without a selection has none.
#[must_use]
pub fn v103_selection_bands(frame: &ScreenFrame) -> Vec<SelectionBand> {
    let mut selected_rows = [false; SCREEN_HEIGHT];
    for (y, row) in frame
        .rgb565_le()
        .as_chunks::<{ SCREEN_WIDTH * 2 }>()
        .0
        .iter()
        .enumerate()
    {
        let matches = row
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pixel| u16::from_le_bytes(**pixel) == V103_SELECTION_RGB565)
            .count();
        if let Some(selected) = selected_rows.get_mut(y) {
            *selected = matches >= V103_SELECTION_MIN_PIXELS_PER_ROW;
        }
    }

    let mut bands = Vec::new();
    let mut start = None;
    for (row, selected) in selected_rows
        .into_iter()
        .chain(std::iter::once(false))
        .enumerate()
    {
        match (start, selected) {
            (None, true) => start = Some(row),
            (Some(top), false) => {
                bands.push(SelectionBand {
                    top,
                    bottom_exclusive: row,
                });
                start = None;
            }
            _ => {}
        }
    }
    bands
}

/// Returns the texts whose middle is on one of the bars.
#[cfg(any(target_os = "macos", doc))]
#[must_use]
pub fn selected_text<'observation>(
    observations: &'observation [super::vision::TextObservation],
    bands: &[SelectionBand],
) -> Vec<&'observation super::vision::TextObservation> {
    observations
        .iter()
        .filter(|observation| {
            let bounds = observation.bounds();
            let center_y = bounds.y() + bounds.height() / 2.0;
            bands
                .iter()
                .any(|band| band.contains_normalized_y(center_y))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        CheckboxState, SCREEN_HEIGHT, SCREEN_WIDTH, SelectionBand, V103_CHECKBOX_LEFT,
        V103_FIRST_ROW_CENTER, V103_ROW_PITCH, V103_SELECTION_MIN_PIXELS_PER_ROW,
        V103_SELECTION_RGB565, v103_checkbox_state, v103_selected_checkbox, v103_selection_bands,
    };
    use crate::screen::{SCREEN_BYTES, ScreenFrame};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn frame_with_selection(top: usize, bottom_exclusive: usize) -> TestResult<ScreenFrame> {
        let mut bytes = vec![0_u8; SCREEN_BYTES];
        for y in top..bottom_exclusive {
            for x in 0..V103_SELECTION_MIN_PIXELS_PER_ROW {
                let offset = (y * SCREEN_WIDTH + x) * 2;
                bytes
                    .get_mut(offset..offset + 2)
                    .ok_or("synthetic selection pixel is out of range")?
                    .copy_from_slice(&V103_SELECTION_RGB565.to_le_bytes());
            }
        }
        Ok(ScreenFrame::from_rgb565_le(bytes)?)
    }

    #[test]
    fn detects_one_exact_contiguous_selection_band() -> TestResult {
        let frame = frame_with_selection(23, 43)?;
        assert_eq!(
            v103_selection_bands(&frame),
            vec![SelectionBand {
                top: 23,
                bottom_exclusive: 43,
            }]
        );
        Ok(())
    }

    #[test]
    fn rejects_rows_below_the_minimum_width() -> TestResult {
        let mut bytes = vec![0_u8; SCREEN_BYTES];
        for x in 0..V103_SELECTION_MIN_PIXELS_PER_ROW - 1 {
            let offset = x * 2;
            bytes
                .get_mut(offset..offset + 2)
                .ok_or("synthetic palette pixel is out of range")?
                .copy_from_slice(&V103_SELECTION_RGB565.to_le_bytes());
        }
        let frame = ScreenFrame::from_rgb565_le(bytes)?;
        assert_eq!(v103_selection_bands(&frame), []);
        Ok(())
    }

    #[test]
    fn normalized_centers_use_top_origin_and_half_open_edges() {
        let band = SelectionBand {
            top: 18,
            bottom_exclusive: 36,
        };
        assert!(band.contains_normalized_y(0.1));
        assert!(!band.contains_normalized_y(0.2));
        assert!(!band.contains_normalized_y(-0.1));
        assert!(!band.contains_normalized_y(f32::NAN));
        assert_eq!(band.height(), 18);
        assert!(band.bottom_exclusive() <= SCREEN_HEIGHT);
    }

    #[test]
    fn checkbox_rows_distinguish_checked_unchecked_and_unknown() -> TestResult {
        let mut bytes = vec![0_u8; SCREEN_BYTES];
        for (slot, checked) in [(0_usize, true), (1, false)] {
            let center = V103_FIRST_ROW_CENTER + V103_ROW_PITCH * slot;
            for y in center - 7..=center + 7 {
                for x in V103_CHECKBOX_LEFT + 1..V103_CHECKBOX_LEFT + 14 {
                    if x == V103_CHECKBOX_LEFT + 1
                        || x == V103_CHECKBOX_LEFT + 13
                        || y == center - 7
                        || y == center + 7
                    {
                        let offset = (y * SCREEN_WIDTH + x) * 2;
                        bytes
                            .get_mut(offset..offset + 2)
                            .ok_or("synthetic checkbox outline is out of range")?
                            .copy_from_slice(&0x7BEF_u16.to_le_bytes());
                    }
                }
            }
            if checked {
                for diagonal in 0..5 {
                    let x = V103_CHECKBOX_LEFT + 4 + diagonal;
                    let y = center + diagonal / 2;
                    let offset = (y * SCREEN_WIDTH + x) * 2;
                    bytes
                        .get_mut(offset..offset + 2)
                        .ok_or("synthetic checkbox check is out of range")?
                        .copy_from_slice(&0xF800_u16.to_le_bytes());
                }
            }
        }
        let frame = ScreenFrame::from_rgb565_le(bytes)?;
        assert_eq!(v103_checkbox_state(&frame, 0), Some(CheckboxState::Checked));
        assert_eq!(
            v103_checkbox_state(&frame, 1),
            Some(CheckboxState::Unchecked)
        );
        assert_eq!(v103_checkbox_state(&frame, 2), None);
        assert_eq!(v103_checkbox_state(&frame, 6), None);
        Ok(())
    }

    #[test]
    fn selected_checkbox_requires_one_exact_selected_row() -> TestResult {
        let mut bytes = vec![0_u8; SCREEN_BYTES];
        let slot = 5;
        let center = V103_FIRST_ROW_CENTER + V103_ROW_PITCH * slot;
        for y in center - 8..center + 8 {
            for x in 0..SCREEN_WIDTH {
                let offset = (y * SCREEN_WIDTH + x) * 2;
                bytes
                    .get_mut(offset..offset + 2)
                    .ok_or("synthetic selection pixel is out of range")?
                    .copy_from_slice(&V103_SELECTION_RGB565.to_le_bytes());
            }
        }
        for y in center - 7..=center + 7 {
            for x in V103_CHECKBOX_LEFT + 1..V103_CHECKBOX_LEFT + 14 {
                if x == V103_CHECKBOX_LEFT + 1
                    || x == V103_CHECKBOX_LEFT + 13
                    || y == center - 7
                    || y == center + 7
                {
                    let offset = (y * SCREEN_WIDTH + x) * 2;
                    bytes
                        .get_mut(offset..offset + 2)
                        .ok_or("synthetic checkbox outline is out of range")?
                        .copy_from_slice(&0x7BEF_u16.to_le_bytes());
                }
            }
        }
        let frame = ScreenFrame::from_rgb565_le(bytes)?;
        assert_eq!(
            v103_selected_checkbox(&frame),
            Some((slot, CheckboxState::Unchecked))
        );

        let blank = ScreenFrame::from_rgb565_le(vec![0_u8; SCREEN_BYTES])?;
        assert_eq!(v103_selected_checkbox(&blank), None);
        Ok(())
    }
}
