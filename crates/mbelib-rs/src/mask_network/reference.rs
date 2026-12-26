// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Recorded output of the training framework, for the tests of both enhancers.

/// A clip and what the trained network made of it in the training framework.
pub(crate) struct Reference {
    pub(crate) clip: Vec<f32>,
    pub(crate) enhanced: Vec<f32>,
}

impl Reference {
    /// Reads a file: the number of samples as `u32`, then the samples of the
    /// clip and those of the output as `f32`, all little-endian.
    pub(crate) fn read(file: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let (length, samples) = file.split_first_chunk().ok_or("a file without a length")?;
        let length = usize::try_from(u32::from_le_bytes(*length))?;
        let samples = samples.as_chunks().0.iter().copied();
        let mut clip: Vec<f32> = samples.map(f32::from_le_bytes).collect();
        let enhanced = clip.split_off(length);
        assert_eq!(enhanced.len(), length, "samples of the output");
        Ok(Self { clip, enhanced })
    }
}

/// Fails when a sample differs from the reference by 0.001 (-60 dBFS) or more.
///
/// The transforms of the two frameworks round differently, and the error
/// function in the network here is an approximation.
pub(crate) fn assert_near(output: &[f32], reference: &[f32]) {
    assert_eq!(output.len(), reference.len(), "one sample for each");
    let differences = output.iter().zip(reference).map(|(a, b)| (a - b).abs());
    let largest = differences.fold(0.0, f32::max);
    assert!(largest < 1e-3, "the samples differ by up to {largest}");
}
