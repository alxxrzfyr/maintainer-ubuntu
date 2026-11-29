use std::{cell::Cell, collections::VecDeque};

use iced::widget::canvas::{self, Cache, Frame, Geometry, LineDash, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Theme, mouse};

/// GPU-cached chart widget supporting single-series sparklines and hero dual-series charts.
///
/// Only clears and re-tessellates its `canvas::Cache` when quantized sample
/// values actually change, keeping idle redraw cost near zero.
#[derive(Debug)]
pub struct SparklineState {
    primary_cache: Cache,
    secondary_cache: Cache,
    grid_cache: Cache,
    last_quantized: Vec<u16>,
    last_secondary: Vec<u16>,
    colors: Cell<Option<[Color; 3]>>,
    invalidation_count: u64,
    min_value: f64,
    max_value: f64,
}

impl SparklineState {
    pub fn new(min_value: f64, max_value: f64) -> Self {
        Self {
            primary_cache: Cache::new(),
            secondary_cache: Cache::new(),
            grid_cache: Cache::new(),
            last_quantized: Vec::new(),
            last_secondary: Vec::new(),
            colors: Cell::new(None),
            invalidation_count: 0,
            min_value,
            max_value,
        }
    }

    /// Update the quantized fingerprint and clear cache only on visual change.
    /// Returns `true` when the cache was invalidated.
    pub fn sync(&mut self, samples: &VecDeque<f64>) -> bool {
        self.sync_series(Some(samples), None)
    }

    pub fn sync_series(
        &mut self,
        primary: Option<&VecDeque<f64>>,
        secondary: Option<&VecDeque<f64>>,
    ) -> bool {
        let range = (self.max_value - self.min_value).max(1e-6);
        let quantize = |samples: Option<&VecDeque<f64>>| {
            samples
                .into_iter()
                .flatten()
                .map(|&v| {
                    let norm = ((v - self.min_value) / range).clamp(0.0, 1.0);
                    (norm * 100.0).round() as u16
                })
                .collect::<Vec<u16>>()
        };
        let (primary, secondary) = (quantize(primary), quantize(secondary));
        let mut changed = false;
        if primary != self.last_quantized {
            self.last_quantized = primary;
            self.primary_cache.clear();
            changed = true;
        }
        if secondary != self.last_secondary {
            self.last_secondary = secondary;
            self.secondary_cache.clear();
            changed = true;
        }
        if changed {
            self.invalidation_count += 1;
        }
        changed
    }

    fn themed_caches(&self, colors: [Color; 3]) -> (&Cache, &Cache, &Cache) {
        if self.colors.replace(Some(colors)) != Some(colors) {
            self.primary_cache.clear();
            self.secondary_cache.clear();
            self.grid_cache.clear();
        }
        (&self.primary_cache, &self.secondary_cache, &self.grid_cache)
    }

    /// Update the dynamic upper bound only when the scale actually shifts.
    pub fn set_max_value(&mut self, max_value: f64) {
        if (self.max_value - max_value).abs() > 1.0 {
            self.max_value = max_value;
            self.last_quantized.clear();
            self.primary_cache.clear();
            self.secondary_cache.clear();
        }
    }

    /// Quantized length for test verification.
    pub fn cached_len(&self) -> usize {
        self.last_quantized.len()
    }

    /// Number of times the GPU geometry cache was actually invalidated.
    pub fn invalidation_count(&self) -> u64 {
        self.invalidation_count
    }

    pub fn view<'a, M: 'a>(
        &'a self,
        samples: &'a VecDeque<f64>,
        color: Color,
        height: f32,
    ) -> Element<'a, M> {
        let (primary_cache, secondary_cache, grid_cache) =
            self.themed_caches([color, Color::TRANSPARENT, Color::TRANSPARENT]);
        iced::widget::canvas(SparklineProgram {
            primary_cache,
            secondary_cache,
            grid_cache,
            samples: Some(samples),
            secondary: None,
            min_value: self.min_value,
            max_value: self.max_value,
            color,
            grid_color: Color::TRANSPARENT,
        })
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
    }

    /// Hero chart view with quiet horizontal reference lines and an optional secondary series.
    pub fn dual_view<'a, M: 'a>(
        &'a self,
        primary: Option<&'a VecDeque<f64>>,
        primary_color: Color,
        secondary: Option<&'a VecDeque<f64>>,
        secondary_color: Color,
        grid_color: Color,
        height: f32,
    ) -> Element<'a, M> {
        let (primary_cache, secondary_cache, grid_cache) =
            self.themed_caches([primary_color, secondary_color, grid_color]);
        iced::widget::canvas(SparklineProgram {
            primary_cache,
            secondary_cache,
            grid_cache,
            samples: primary,
            secondary: secondary.map(|samples| (samples, secondary_color)),
            min_value: self.min_value,
            max_value: self.max_value,
            color: primary_color,
            grid_color,
        })
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
    }
}

struct SparklineProgram<'a> {
    primary_cache: &'a Cache,
    secondary_cache: &'a Cache,
    grid_cache: &'a Cache,
    samples: Option<&'a VecDeque<f64>>,
    secondary: Option<(&'a VecDeque<f64>, Color)>,
    min_value: f64,
    max_value: f64,
    color: Color,
    grid_color: Color,
}

impl<M> canvas::Program<M> for SparklineProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let grid_geom = self
            .grid_cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                if bounds.width <= 1.0 || bounds.height <= 1.0 {
                    return;
                }
                let inset_y = if self.grid_color.a > 0.0 { 6.0 } else { 2.0 };
                let h = bounds.height - 2.0 * inset_y;

                if bounds.height >= 100.0 && self.grid_color.a > 0.0 {
                    for frac in [0.0_f32, 0.25, 0.50, 0.75, 1.0] {
                        let y = inset_y + h * frac;
                        let line = Path::line(Point::new(0.0, y), Point::new(bounds.width, y));
                        frame.stroke(
                            &line,
                            Stroke::default()
                                .with_width(1.0)
                                .with_color(self.grid_color),
                        );
                    }
                    for fraction in [0.2_f32, 0.4, 0.6, 0.8] {
                        let x = bounds.width * fraction;
                        frame.stroke(
                            &Path::line(
                                Point::new(x, inset_y),
                                Point::new(x, bounds.height - inset_y),
                            ),
                            Stroke::default().with_width(1.0).with_color(Color {
                                a: 0.48,
                                ..self.grid_color
                            }),
                        );
                    }
                }
            });

        let sec_geom = self
            .secondary_cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                if bounds.width <= 1.0 || bounds.height <= 1.0 {
                    return;
                }
                let inset_y = if self.grid_color.a > 0.0 { 6.0 } else { 2.0 };
                let h = bounds.height - 2.0 * inset_y;
                let range = self.max_value - self.min_value;
                if range <= 0.0 {
                    return;
                }
                let y_for = |val: f64| -> f32 {
                    let norm = ((val - self.min_value) / range).clamp(0.0, 1.0) as f32;
                    inset_y + h * (1.0 - norm)
                };
                if let Some((sec_samples, sec_color)) = self.secondary {
                    let sn = sec_samples.len();
                    match sn {
                        0 => {}
                        1 => {
                            frame.fill(
                                &Path::circle(
                                    Point::new(bounds.width - 2.0, y_for(sec_samples[0])),
                                    2.0,
                                ),
                                sec_color,
                            );
                        }
                        _ => {
                            let step = bounds.width / (sn - 1) as f32;
                            let sec_path = Path::new(|b| {
                                for (i, &val) in sec_samples.iter().enumerate() {
                                    let pt = Point::new(i as f32 * step, y_for(val));
                                    if i == 0 {
                                        b.move_to(pt);
                                    } else {
                                        b.line_to(pt);
                                    }
                                }
                            });
                            frame.stroke(
                                &sec_path,
                                Stroke {
                                    line_dash: LineDash {
                                        segments: &[5.0, 4.0],
                                        offset: 0,
                                    },
                                    ..Stroke::default().with_width(1.75).with_color(sec_color)
                                },
                            );
                        }
                    }
                }
            });

        let geom = self
            .primary_cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                if bounds.width <= 1.0 || bounds.height <= 1.0 {
                    return;
                }
                let inset_y = if self.grid_color.a > 0.0 { 6.0 } else { 2.0 };
                let h = bounds.height - 2.0 * inset_y;

                let range = self.max_value - self.min_value;
                if range <= 0.0 {
                    return;
                }

                let y_for = |val: f64| -> f32 {
                    let norm = ((val - self.min_value) / range).clamp(0.0, 1.0) as f32;
                    inset_y + h * (1.0 - norm)
                };

                let Some(samples) = self.samples.filter(|samples| !samples.is_empty()) else {
                    return;
                };
                let n = samples.len();
                if n == 1 {
                    frame.fill(
                        &Path::circle(Point::new(bounds.width - 2.0, y_for(samples[0])), 2.0),
                        self.color,
                    );
                    return;
                }
                let step = bounds.width / (n - 1) as f32;
                let floor = bounds.height - inset_y;

                let fill_path = Path::new(|b| {
                    b.move_to(Point::new(0.0, floor));
                    for (i, &val) in samples.iter().enumerate() {
                        b.line_to(Point::new(i as f32 * step, y_for(val)));
                    }
                    b.line_to(Point::new((n - 1) as f32 * step, floor));
                    b.close();
                });
                frame.fill(
                    &fill_path,
                    Color {
                        a: 0.14,
                        ..self.color
                    },
                );

                let stroke_path = Path::new(|b| {
                    for (i, &val) in samples.iter().enumerate() {
                        let pt = Point::new(i as f32 * step, y_for(val));
                        if i == 0 {
                            b.move_to(pt);
                        } else {
                            b.line_to(pt);
                        }
                    }
                });
                frame.stroke(
                    &stroke_path,
                    Stroke::default().with_width(2.0).with_color(self.color),
                );
                if let Some(&latest) = samples.back().filter(|_| self.grid_color.a > 0.0) {
                    frame.fill(
                        &Path::circle(Point::new(bounds.width - 2.0, y_for(latest)), 2.0),
                        self.color,
                    );
                }
            });
        vec![grid_geom, sec_geom, geom]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_chart_invalidates_when_only_memory_changes_or_becomes_unavailable() {
        let mut state = SparklineState::new(0.0, 100.0);
        let cpu = VecDeque::from([10.0, 20.0]);
        let mut memory = VecDeque::from([40.0, 40.0]);
        assert!(state.sync_series(Some(&cpu), Some(&memory)));
        assert!(!state.sync_series(Some(&cpu), Some(&memory)));
        memory[1] = 42.0;
        assert!(state.sync_series(Some(&cpu), Some(&memory)));
        assert!(state.sync_series(Some(&cpu), None));
        assert!(!state.sync_series(Some(&cpu), None));
    }
}
