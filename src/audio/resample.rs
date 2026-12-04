use anyhow::{Result, ensure};
use rtrb::Consumer;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, audioadapter_buffers::direct::InterleavedSlice, calculate_cutoff,
};

const BLOCK: usize = 64;

pub struct Adaptive {
    filter: Async<f64>,
    input: Vec<f64>,
    output: Vec<f64>,
    channels: usize,
    next: usize,
    correction_ppm: i32,
}

impl Adaptive {
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Result<Self> {
        let ratio = f64::from(output_rate) / f64::from(input_rate);
        let sinc_len = 128;
        let window = WindowFunction::BlackmanHarris2;
        let filter = Async::new_sinc(
            ratio,
            1.01,
            &SincInterpolationParameters {
                sinc_len,
                f_cutoff: Some(calculate_cutoff::<f32>(sinc_len, window) / 1.01),
                oversampling_factor: 128,
                interpolation: SincInterpolationType::Linear,
                window,
            },
            BLOCK,
            channels,
            FixedAsync::Output,
        )?;
        ensure!(
            filter.output_frames_max() == BLOCK,
            "unexpected resampler block size"
        );
        Ok(Self {
            input: vec![0.0; filter.input_frames_max() * channels],
            output: vec![0.0; BLOCK * channels],
            channels,
            filter,
            next: BLOCK,
            correction_ppm: 0,
        })
    }

    pub fn input_frames_max(&self) -> usize {
        self.filter.input_frames_max()
    }

    pub fn output_delay(&self) -> usize {
        self.filter.output_delay()
    }

    pub fn reset(&mut self) {
        self.filter.reset();
        self.next = BLOCK;
        self.correction_ppm = 0;
    }

    pub fn frame(
        &mut self,
        queue: &mut Consumer<f64>,
        correction_ppm: i32,
    ) -> Result<Option<&[f64]>, ()> {
        if self.next == BLOCK {
            if self.correction_ppm != correction_ppm {
                let ratio = 1.0 / (1.0 + f64::from(correction_ppm) / 1e6);
                self.filter
                    .set_resample_ratio_relative(ratio, true)
                    .map_err(|_| ())?;
                self.correction_ppm = correction_ppm;
            }
            let frames = self.filter.input_frames_next();
            let Ok(chunk) = queue.read_chunk(frames * self.channels) else {
                return Ok(None);
            };
            let (first, second) = chunk.as_slices();
            let input = &mut self.input[..frames * self.channels];
            let (head, tail) = input.split_at_mut(first.len());
            head.copy_from_slice(first);
            tail.copy_from_slice(second);
            let source = InterleavedSlice::new(input, self.channels, frames).map_err(|_| ())?;
            let mut sink = InterleavedSlice::new_mut(&mut self.output, self.channels, BLOCK)
                .map_err(|_| ())?;
            self.filter
                .process_into_buffer(&source, &mut sink, None)
                .map_err(|_| ())?;
            chunk.commit_all();
            self.next = 0;
        }
        let start = self.next * self.channels;
        self.next += 1;
        Ok(Some(&self.output[start..start + self.channels]))
    }
}
