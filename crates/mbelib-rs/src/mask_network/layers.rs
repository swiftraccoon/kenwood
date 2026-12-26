// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Layers of the network, and the weights they read from a model file.
//!
//! The training framework computes each output value on its own and adds its
//! products in the order of the weights in the file. The layers here add the
//! same products in the same order, but for all outputs that share a weight or
//! an input at once. The sums are the same to the last bit, and the compiler
//! can use vector instructions.

use super::{BINS, RECURRENCE_IN, Reduced};

/// Weights of a model file that no layer has read yet.
///
/// A file holds the weights of all layers as little-endian `f32` values. Its
/// length is checked when the crate is compiled, so it cannot run out.
pub(crate) struct Weights<'a> {
    rest: &'a [[u8; 4]],
}

impl<'a> Weights<'a> {
    /// All weights of `file`.
    pub(crate) const fn new(file: &'a [u8]) -> Self {
        Self {
            rest: file.as_chunks().0,
        }
    }

    /// The next `count` weights.
    fn take(&mut self, count: usize) -> Vec<f32> {
        let (taken, rest) = self
            .rest
            .split_at_checked(count)
            .unwrap_or((self.rest, &[]));
        self.rest = rest;
        taken.iter().copied().map(f32::from_le_bytes).collect()
    }

    /// A matrix that the file holds output by output, turned into one run of
    /// `outputs` weights for each input.
    fn take_matrix(&mut self, inputs: usize, outputs: usize) -> Vec<f32> {
        let by_output = self.take(inputs * outputs);
        (0..inputs)
            .flat_map(|input| by_output.iter().skip(input).step_by(inputs))
            .copied()
            .collect()
    }
}

/// Shape of a convolution over the bins of a column and its neighbours.
#[derive(Clone, Copy)]
pub(super) struct ConvShape {
    /// Input channels.
    pub(super) inputs: usize,
    /// Output channels.
    pub(super) outputs: usize,
    /// Groups of channels. An output sees the inputs of its own group.
    pub(super) groups: usize,
    /// Bins under the kernel.
    pub(super) bins: usize,
    /// Columns under the kernel: 1, or 3 for a column and both neighbours.
    pub(super) columns: usize,
    /// Input bins from one output bin to the next.
    pub(super) stride: usize,
    /// Absent bins before the first bin and behind the last that the kernel
    /// reaches.
    pub(super) padding: usize,
}

impl ConvShape {
    /// Weights of one output channel.
    const fn kernel(self) -> usize {
        self.inputs / self.groups * self.bins * self.columns
    }

    /// Weights and biases of the layer.
    pub(super) const fn weights(self) -> usize {
        self.outputs * (self.kernel() + 1)
    }
}

/// A convolution.
pub(super) struct Conv {
    shape: ConvShape,
    /// Weights by output channel, input channel of the group, bin and column.
    weights: Vec<f32>,
    /// One value for each output channel.
    biases: Vec<f32>,
}

impl Conv {
    pub(super) fn read(weights: &mut Weights<'_>, shape: ConvShape) -> Self {
        Self {
            shape,
            weights: weights.take(shape.outputs * shape.kernel()),
            biases: weights.take(shape.outputs),
        }
    }

    /// Computes one column.
    ///
    /// `columns` are the input columns under the kernel, `None` where the clip
    /// has none. Absent columns and bins add nothing.
    pub(super) fn run<const OUTPUT_BINS: usize>(
        &self,
        columns: &[Option<&[[f32; BINS]]>],
        out: &mut [[f32; OUTPUT_BINS]],
    ) {
        let shape = self.shape;
        let inputs = shape.inputs / shape.groups;
        let outputs = shape.outputs / shape.groups;
        let kernels = self.weights.chunks_exact(shape.kernel()).zip(&self.biases);
        for (channel, (out, (kernel, bias))) in out.iter_mut().zip(kernels).enumerate() {
            out.fill(*bias);
            let first_input = channel / outputs * inputs;
            let kernel = kernel.chunks_exact(shape.bins * shape.columns);
            for (input, weights) in (first_input..).zip(kernel) {
                for (bin, weights) in weights.chunks_exact(shape.columns).enumerate() {
                    for (column, weight) in columns.iter().zip(weights) {
                        if let Some(values) = column.and_then(|column| column.get(input)) {
                            shape.add_products(values, bin, *weight, out);
                        }
                    }
                }
            }
        }
    }
}

impl ConvShape {
    /// Adds the products of one weight to an output channel: the weight for bin
    /// `bin` of the kernel, times the values of an input channel.
    fn add_products(self, values: &[f32; BINS], bin: usize, weight: f32, out: &mut [f32]) {
        // The first outputs, for which the bin lies before the first value.
        let absent = self.padding.saturating_sub(bin).div_ceil(self.stride);
        let first = absent * self.stride + bin - self.padding;
        let out = out.iter_mut().skip(absent);
        let values = values.get(first..).unwrap_or_default();
        if self.stride == 1 {
            for (out, value) in out.zip(values) {
                *out = value.mul_add(weight, *out);
            }
        } else {
            for (out, value) in out.zip(values.iter().step_by(self.stride)) {
                *out = value.mul_add(weight, *out);
            }
        }
    }
}

/// A layer in which each output sees all inputs.
pub(super) struct Dense {
    /// A run of weights, one for each output, for each input.
    weights: Vec<f32>,
    /// One value for each output.
    biases: Vec<f32>,
}

impl Dense {
    /// Weights and biases of the layer.
    pub(super) const fn weights(inputs: usize, outputs: usize) -> usize {
        (inputs + 1) * outputs
    }

    pub(super) fn read(weights: &mut Weights<'_>, inputs: usize, outputs: usize) -> Self {
        Self {
            weights: weights.take_matrix(inputs, outputs),
            biases: weights.take(outputs),
        }
    }

    pub(super) fn run(&self, inputs: &[f32], out: &mut [f32]) {
        out.copy_from_slice(&self.biases);
        for (input, weights) in inputs.iter().zip(self.weights.chunks_exact(out.len())) {
            for (out, weight) in out.iter_mut().zip(weights) {
                *out = weight.mul_add(*input, *out);
            }
        }
    }
}

/// A gated recurrent unit with `HIDDEN` values that carry over from column to
/// column.
pub(crate) struct Gru<const HIDDEN: usize> {
    /// From the input to the gates.
    input: Dense,
    /// From the values of the column before to the gates.
    hidden: Dense,
}

impl<const HIDDEN: usize> Gru<HIDDEN> {
    /// Outputs of the two layers: the reset gate, the update gate and the new
    /// value, for each hidden value.
    const GATES: usize = 3 * HIDDEN;

    /// Weights and biases of the unit.
    pub(crate) const WEIGHTS: usize =
        Dense::weights(RECURRENCE_IN, Self::GATES) + Dense::weights(HIDDEN, Self::GATES);

    /// Reads the weights of both layers, then the biases of both.
    pub(crate) fn read(weights: &mut Weights<'_>) -> Self {
        let from_input = weights.take_matrix(RECURRENCE_IN, Self::GATES);
        let from_hidden = weights.take_matrix(HIDDEN, Self::GATES);
        Self {
            input: Dense {
                weights: from_input,
                biases: weights.take(Self::GATES),
            },
            hidden: Dense {
                weights: from_hidden,
                biases: weights.take(Self::GATES),
            },
        }
    }

    /// Moves on by one column: `hidden` turns from the values of the column
    /// before into those of this one. All are zero before the first.
    pub(crate) fn step(&self, input: &Reduced, hidden: &mut [f32; HIDDEN]) {
        let mut from_input = [[0.0; HIDDEN]; 3];
        let mut from_hidden = [[0.0; HIDDEN]; 3];
        self.input
            .run(input.as_flattened(), from_input.as_flattened_mut());
        self.hidden.run(hidden, from_hidden.as_flattened_mut());
        let [input_reset, input_update, input_new] = from_input;
        let [hidden_reset, hidden_update, hidden_new] = from_hidden;
        let gates = input_reset
            .into_iter()
            .zip(hidden_reset)
            .zip(input_update.into_iter().zip(hidden_update))
            .zip(input_new.into_iter().zip(hidden_new));
        for (value, ((reset, update), new)) in hidden.iter_mut().zip(gates) {
            let reset = sigmoid(reset.0 + reset.1);
            let update = sigmoid(update.0 + update.1);
            let remembered = reset * new.1;
            let new = (new.0 + remembered).tanh();
            *value = (1.0 - update).mul_add(new, update * *value);
        }
    }
}

/// Replaces every value by its [`gelu`].
pub(super) fn activate<const BINS: usize>(column: &mut [[f32; BINS]]) {
    for value in column.as_flattened_mut() {
        *value = gelu(*value);
    }
}

/// The exact Gaussian error linear unit, with the error function from
/// Abramowitz and Stegun 7.1.26 (error at most 1.5e-7).
pub(super) fn gelu(x: f32) -> f32 {
    let z = x / std::f32::consts::SQRT_2;
    let t = 1.0 / z.abs().mul_add(0.327_591_1, 1.0);
    let poly = t * t.mul_add(
        t.mul_add(
            t.mul_add(t.mul_add(1.061_405_4, -1.453_152_1), 1.421_413_7),
            -0.284_496_74,
        ),
        0.254_829_6,
    );
    let erf_tail = poly * (-z * z).exp();
    let erf_abs = 1.0 - erf_tail;
    let erf = if z < 0.0 { -erf_abs } else { erf_abs };
    0.5 * x * (1.0 + erf)
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[cfg(test)]
mod tests {
    use super::super::{Analysis, Synthesis};
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Made-up numbers from -1 to 1.
    fn numbers(seed: u32, count: usize) -> Result<Vec<f32>, std::num::TryFromIntError> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                Ok(f32::from(u16::try_from(state >> 16)?) / 32_768.0 - 1.0)
            })
            .collect()
    }

    fn file(weights: &[f32]) -> Vec<u8> {
        weights.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|value| value.to_bits()).collect()
    }

    /// The output of a convolution, one value after the other.
    fn convolution<const OUTPUT_BINS: usize>(
        shape: ConvShape,
        weights: &[f32],
        columns: &[Option<&[[f32; BINS]]>],
    ) -> Option<Vec<f32>> {
        let inputs = shape.inputs / shape.groups;
        let outputs = shape.outputs / shape.groups;
        let (weights, biases) = weights.split_at_checked(shape.outputs * shape.kernel())?;
        let mut out = Vec::new();
        for channel in 0..shape.outputs {
            for bin in 0..OUTPUT_BINS {
                let mut sum = *biases.get(channel)?;
                let mut kernel = weights.iter().skip(channel * shape.kernel());
                for input in 0..inputs {
                    let input = channel / outputs * inputs + input;
                    for kernel_bin in 0..shape.bins {
                        let bin = (bin * shape.stride + kernel_bin).checked_sub(shape.padding);
                        for column in columns {
                            let weight = kernel.next()?;
                            if let (Some(column), Some(bin @ 0..BINS)) = (column, bin) {
                                sum = column.get(input)?.get(bin)?.mul_add(*weight, sum);
                            }
                        }
                    }
                }
                out.push(sum);
            }
        }
        Some(out)
    }

    /// Compares a layer that has made-up weights with [`convolution`].
    fn check<const OUTPUT_BINS: usize>(
        shape: ConvShape,
        columns: &[Option<&[[f32; BINS]]>],
    ) -> TestResult {
        let weights = numbers(1, shape.weights())?;
        let file = file(&weights);
        let layer = Conv::read(&mut Weights::new(&file), shape);
        let mut out = vec![[f32::NAN; OUTPUT_BINS]; shape.outputs];
        layer.run(columns, &mut out);
        let expected = convolution::<OUTPUT_BINS>(shape, &weights, columns);
        let expected = expected.ok_or("too few weights")?;
        assert_eq!(bits(out.as_flattened()), bits(&expected), "all outputs");
        Ok(())
    }

    #[test]
    fn a_convolution_adds_each_output_in_the_order_of_the_file() -> TestResult {
        let values = numbers(2, 3 * 4 * BINS)?;
        let [before, middle, after] = values.as_chunks().0.as_chunks::<4>().0 else {
            return Err("not three columns with four channels".into());
        };
        let grouped = ConvShape {
            inputs: 4,
            outputs: 6,
            groups: 2,
            bins: 5,
            columns: 3,
            stride: 1,
            padding: 2,
        };
        check::<BINS>(grouped, &[Some(before), Some(middle), Some(after)])?;
        check::<BINS>(grouped, &[None, Some(middle), Some(after)])?;
        check::<BINS>(grouped, &[Some(before), Some(middle), None])?;
        let reducing = ConvShape {
            inputs: 4,
            outputs: 2,
            groups: 1,
            bins: 4,
            columns: 1,
            stride: 4,
            padding: 0,
        };
        check::<32>(reducing, &[Some(middle)])
    }

    #[test]
    fn a_dense_layer_adds_each_output_in_the_order_of_the_file() -> TestResult {
        let weights = numbers(5, Dense::weights(11, 7))?;
        let file = file(&weights);
        let layer = Dense::read(&mut Weights::new(&file), 11, 7);
        let inputs = numbers(6, 11)?;
        let mut out = [f32::NAN; 7];
        layer.run(&inputs, &mut out);

        let (weights, biases) = weights.split_at_checked(77).ok_or("too few weights")?;
        let expected: Vec<f32> = weights
            .as_chunks::<11>()
            .0
            .iter()
            .zip(biases)
            .map(|(weights, bias)| {
                let products = weights.iter().zip(&inputs);
                products.fold(*bias, |sum, (weight, input)| weight.mul_add(*input, sum))
            })
            .collect();
        assert_eq!(bits(&out), bits(&expected), "seven sums of eleven products");
        Ok(())
    }

    #[test]
    fn every_part_reads_the_number_of_weights_that_it_states() {
        fn left(stated: usize, read: impl FnOnce(&mut Weights<'_>)) -> usize {
            let file = vec![0; 4 * (stated + 5)];
            let mut weights = Weights::new(&file);
            read(&mut weights);
            weights.rest.len()
        }
        let left = [
            left(Analysis::WEIGHTS, |weights| drop(Analysis::read(weights))),
            left(Gru::<128>::WEIGHTS, |weights| {
                drop(Gru::<128>::read(weights));
            }),
            left(Gru::<256>::WEIGHTS, |weights| {
                drop(Gru::<256>::read(weights));
            }),
            left(Synthesis::WEIGHTS, |weights| drop(Synthesis::read(weights))),
        ];
        assert_eq!(left, [5; 4], "the five weights behind each part are left");
    }
}
