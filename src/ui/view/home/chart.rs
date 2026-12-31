use super::*;
use gpui_kit::component::plot::{
    AxisLabelSide, AxisText, Grid, Plot, PlotAxis, PlotElement, TooltipState,
    tooltip::{CrossLine, Dot, Tooltip as ChartTooltip},
};

const SERIES: [Tone; 2] = [ACCENT, POSITIVE];
const SCALE_TRANSITION: Duration = Duration::from_millis(350);

fn clock(time: time::Time) -> String {
    let (h, m, s) = time.as_hms();
    format!("{h:02}:{m:02}:{s:02}")
}

fn ceiling(peak: u64) -> f32 {
    if peak == 0 {
        1024.
    } else {
        peak.max(4).checked_next_power_of_two().unwrap_or(u64::MAX) as f32
    }
}

// Move the viewport on the monotonic clock. If sampling stops, never
// extrapolate a rate past the last actual reading.
fn playback_end(now: Instant, latest: Option<Instant>, reduce_motion: bool) -> Instant {
    match latest {
        None => now,
        Some(at) if reduce_motion => at,
        Some(at) => now.checked_sub(SPEED_DELAY).unwrap_or(now).min(at),
    }
}

// Only the vertical scale transitions when a peak enters or leaves history.
// Blend pixels per byte so large scale changes move the existing line smoothly.
struct Scale {
    from: f32,
    to: f32,
    start: Instant,
}

impl Scale {
    fn new(top: f32, now: Instant) -> Self {
        Self {
            from: top,
            to: top,
            start: now,
        }
    }

    fn update(&mut self, target: f32, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.start);
        let top = if self.from == self.to || elapsed >= SCALE_TRANSITION {
            self.to
        } else {
            let t = elapsed.as_secs_f32() / SCALE_TRANSITION.as_secs_f32();
            let t = t * t * (3. - 2. * t);
            ((1. - t) / self.from + t / self.to).recip()
        };
        if self.to != target {
            self.from = top;
            self.to = target;
            self.start = now;
        }
        top
    }
}

struct SpeedChart {
    samples: Vec<SpeedSample>,
    labels: [&'static str; 2],
    title: &'static str,
    end: Instant,
    wall: time::Time,
    top: f32,
}

pub(super) fn speed_chart(
    samples: &VecDeque<SpeedSample>,
    upload: &'static str,
    download: &'static str,
    title: &'static str,
) -> impl IntoElement {
    SpeedChart {
        samples: samples.iter().copied().collect(),
        labels: [upload, download],
        title,
        end: Instant::now(),
        wall: time::Time::MIDNIGHT,
        top: ceiling(0),
    }
}

impl IntoElement for SpeedChart {
    type Element = PlotElement<Self>;

    fn into_element(self) -> Self::Element {
        PlotElement::new(self)
    }
}

fn plot_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        bounds.origin + point(px(72.), px(7.)),
        size(
            (bounds.size.width - px(72.)).max(px(0.)),
            (bounds.size.height - px(29.)).max(px(0.)),
        ),
    )
}

impl SpeedChart {
    // Keep subpixel positions past both edges so the visible segment already
    // has its final shape as it crosses the right edge.
    fn x(&self, rect: Bounds<Pixels>, sample: &SpeedSample) -> Pixels {
        let offset = if sample.at > self.end {
            (sample.at - self.end).as_secs_f32()
        } else {
            -(self.end - sample.at).as_secs_f32()
        };
        rect.right() + rect.size.width * (offset / SPEED_WINDOW.as_secs_f32())
    }

    fn project(&self, rect: Bounds<Pixels>, sample: &SpeedSample, series: usize) -> Point<Pixels> {
        let value = [sample.tx, sample.rx][series] as f32 / self.top;
        point(
            self.x(rect, sample),
            rect.bottom() - rect.size.height * value.min(1.),
        )
    }

    fn nearest_sample(&self, rect: Bounds<Pixels>, x: Pixels) -> Option<(usize, &SpeedSample)> {
        // Keep the tooltip visible between seconds on a wide or maximised window.
        let radius = (rect.size.width
            * (SPEED_MAX_GAP.as_secs_f32() / SPEED_WINDOW.as_secs_f32() / 2.))
            .max(px(4.));
        let distance = |s: &SpeedSample| (self.x(rect, s) - x).abs();
        self.samples
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                self.end
                    .checked_duration_since(s.at)
                    .is_some_and(|age| age <= SPEED_WINDOW)
            })
            .min_by_key(|(_, s)| distance(s))
            .filter(|(_, s)| distance(s) <= radius)
    }

    fn axes(&self, rect: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Size { width, height } = rect.size;
        let color = rgb(MUTED).into();
        let divisions = if width < px(500.) { 3 } else { 6 };
        Grid::new()
            .y((0..4).map(|i| height * (i as f32 / 4.)))
            .stroke(rgb(RULE))
            .dash_array(&[px(3.), px(3.)])
            .paint(&rect, window);
        PlotAxis::new()
            .stroke(rgb(LINE))
            .x(height)
            .y(px(0.))
            .y_label_side(AxisLabelSide::Start)
            .x_label((0..=divisions).map(|i| {
                let time = self.wall - SPEED_WINDOW * (divisions - i) / divisions;
                AxisText::new(clock(time), width * (i as f32 / divisions as f32), color).align(
                    match i {
                        0 => TextAlign::Left,
                        n if n == divisions => TextAlign::Right,
                        _ => TextAlign::Center,
                    },
                )
            }))
            .y_label((0..=4).map(|i| {
                let fraction = i as f32 / 4.;
                let label = rate((self.top * fraction).round() as u64);
                AxisText::new(label, height * (1. - fraction), color).align(TextAlign::Right)
            }))
            .paint(&rect, window, cx);
    }
}

impl Plot for SpeedChart {
    fn id(&self) -> Option<ElementId> {
        Some("live-speed".into())
    }

    fn accessibility_label(&self) -> Option<SharedString> {
        Some(self.title.into())
    }

    fn interactive(&self) -> bool {
        !self.samples.is_empty()
    }

    fn prepaint(
        &mut self,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let now = Instant::now();
        let latest = self.samples.last().map(|s| s.at);
        let reduced = cx.reduce_motion();
        self.end = playback_end(now, latest, reduced);
        self.wall = local_clock() - now.saturating_duration_since(self.end);
        let peak = self
            .samples
            .iter()
            .map(|s| s.tx.max(s.rx))
            .max()
            .unwrap_or(0);
        let target = ceiling(peak);
        self.top = target;
        if window.is_visible() && !reduced && peak > 0 {
            let scale =
                window.use_keyed_state("live-speed-scale", cx, |_, _| Scale::new(target, now));
            self.top = scale.update(cx, |scale, _| scale.update(target, now));
            if latest.is_some_and(|at| self.end < at) || self.top != target {
                window.request_animation_frame();
            }
        }
        vec![]
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let rect = plot_area(bounds);
        if rect.size.width <= px(0.) || rect.size.height <= px(0.) {
            return;
        }
        self.axes(rect, window, cx);
        // Compute tangents using the neighbours outside the mask as well.
        window.with_content_mask(Some(ContentMask { bounds: rect }), |window| {
            // Leave holes after suspend or missing samples.
            for run in self
                .samples
                .chunk_by(|a, b| b.at.saturating_duration_since(a.at) <= SPEED_MAX_GAP)
            {
                // Keep narrow requests visible over a larger simultaneous download.
                for (series, tint) in SERIES.into_iter().enumerate().rev() {
                    let points: Vec<_> =
                        run.iter().map(|s| self.project(rect, s, series)).collect();
                    draw_curve(&points, rect.bottom(), tint, window);
                }
            }
        });
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _: &App,
    ) -> Option<TooltipState> {
        let rect = plot_area(Bounds::new(Point::default(), bounds.size));
        if !rect.contains(&position) {
            return None;
        }
        let (index, sample) = self.nearest_sample(rect, position.x)?;
        let dots = (0..2).map(|i| self.project(rect, sample, i)).collect();
        Some(TooltipState::new(
            index,
            point(self.x(rect, sample), position.y),
            dots,
        ))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<AnyElement> {
        let sample = self.samples.get(state.index)?;
        let time = self.wall - self.end.saturating_duration_since(sample.at);
        let height = plot_area(bounds).size.height.as_f32();
        Some(
            ChartTooltip::new(cursor, bounds.size)
                .gap(px(8.))
                .title(clock(time))
                .row(rgb(ACCENT), self.labels[0], rate(sample.tx))
                .row(rgb(POSITIVE), self.labels[1], rate(sample.rx))
                .cross_line(CrossLine::new(state.cross_line).span(7., height))
                .dots(state.dots.iter().zip(SERIES).map(|(&p, tint)| {
                    Dot::new(p)
                        .size(px(7.))
                        .halo(px(16.))
                        .stroke(rgb(SURFACE).into())
                        .fill(rgb(tint).into())
                }))
                .into_any_element(),
        )
    }
}

fn slope(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    (b.y - a.y).as_f32() / (b.x - a.x).as_f32().max(0.001)
}

// Harmonic-mean tangents keep each cubic within its readings, flattening at extrema.
fn tangent(a: f32, b: f32) -> f32 {
    if a * b <= 0. {
        0.
    } else {
        2. * a * b / (a + b)
    }
}

fn draw_curve(points: &[Point<Pixels>], bottom: Pixels, tint: Tone, window: &mut Window) {
    let first = points[0];
    if points.len() == 1 {
        let bounds = Bounds::new(first - point(px(2.), px(2.)), size(px(4.), px(4.)));
        window.paint_quad(fill(bounds, rgb(tint)).corner_radii(px(2.)));
        return;
    }
    let mut area = PathBuilder::fill();
    let mut line = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: 1.6,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    }));
    area.move_to(first);
    line.move_to(first);
    let mut left = 0.;
    for (i, pair) in points.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let right = points
            .get(i + 2)
            .map_or(0., |&c| tangent(slope(a, b), slope(b, c)));
        let dx = (b.x - a.x) / 3.;
        let p = a + point(dx, dx * left);
        let q = b - point(dx, dx * right);
        line.cubic_bezier_to(b, p, q);
        area.cubic_bezier_to(b, p, q);
        left = right;
    }
    area.line_to(point(points[points.len() - 1].x, bottom));
    area.line_to(point(first.x, bottom));
    area.close();
    if let Ok(path) = area.build() {
        window.paint_path(
            path,
            linear_gradient(
                180.,
                linear_color_stop(rgb(tint), 0.).opacity(0.18),
                linear_color_stop(rgb(tint), 1.).opacity(0.015),
            ),
        );
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, rgb(tint));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SCALE_TRANSITION, SPEED_DELAY, SPEED_WINDOW, Scale, SpeedChart, SpeedSample, clock,
        playback_end, tangent,
    };
    use gpui_kit::{Bounds, Point, px, size};
    use std::time::{Duration, Instant};

    #[test]
    fn axis_uses_clock_time_across_midnight() {
        let now = time::Time::from_hms(0, 2, 5).unwrap();
        assert_eq!(clock(now), "00:02:05");
        assert_eq!(clock(now - SPEED_WINDOW), "23:59:05");
    }

    #[test]
    fn full_height_samples_scroll_continuously_across_arrivals() {
        let start = Instant::now();
        let sample = SpeedSample {
            at: start + Duration::from_secs(8),
            tx: 64,
            rx: 0,
        };
        let rect = Bounds::new(Point::default(), size(px(540.), px(100.)));
        let mut chart = SpeedChart {
            samples: vec![sample],
            labels: ["", ""],
            title: "",
            end: start,
            wall: time::Time::MIDNIGHT,
            top: 128.,
        };
        // The same point travels 0.75 px each quarter-second, including the
        // frame a new reading arrives and the instant it enters the viewport.
        for step in 0..=8 {
            let now = start + Duration::from_millis(9500 + 250 * step);
            let latest = start + Duration::from_secs((now - start).as_secs());
            chart.end = playback_end(now, Some(latest), false);
            let point = chart.project(rect, &sample, 0);
            let expected = 542.25 - step as f32 * 0.75;
            assert!((point.x.as_f32() - expected).abs() < 0.001);
            assert_eq!(point.y, px(50.));
        }
    }

    #[test]
    fn wide_plot_hover_finds_visible_readings_only() {
        let first = Instant::now();
        let end = first + SPEED_WINDOW;
        let chart = SpeedChart {
            samples: [0, 1, 2, 180, 181]
                .map(|second| SpeedSample {
                    at: first + Duration::from_secs(second),
                    tx: second,
                    rx: 0,
                })
                .to_vec(),
            labels: ["", ""],
            title: "",
            end: end + Duration::from_millis(800),
            wall: time::Time::MIDNIGHT,
            top: 256.,
        };
        let rect = Bounds::new(Point::default(), size(px(1800.), px(100.)));
        // Ten pixels between seconds. Hover halfway, then at the buffered edge.
        assert_eq!(chart.nearest_sample(rect, px(6.75)).unwrap().1.tx, 1);
        assert_eq!(chart.nearest_sample(rect, rect.right()).unwrap().1.tx, 180);
        assert!(chart.nearest_sample(rect, px(900.)).is_none());
    }

    #[test]
    fn playback_stops_at_last_sample_and_respects_reduced_motion() {
        let latest = Instant::now() + SPEED_DELAY;
        let later = latest + Duration::from_secs(10);
        assert_eq!(
            playback_end(latest, Some(latest), false),
            latest - SPEED_DELAY
        );
        assert_eq!(playback_end(later, Some(latest), false), latest);
        assert_eq!(playback_end(latest, Some(latest), true), latest);
        assert_eq!(playback_end(later, None, false), later);
    }

    #[test]
    fn rescale_moves_existing_points_smoothly_and_settles_before_peak_enters() {
        let now = Instant::now();
        let mut scale = Scale::new(128., now);
        assert_eq!(scale.update(65536., now), 128.);
        let mid = scale.update(65536., now + SCALE_TRANSITION / 2);
        assert!((128. / mid - 0.5).abs() < 0.002);
        assert_eq!(scale.update(65536., now + SCALE_TRANSITION), 65536.);
    }

    #[test]
    fn curve_flattens_at_turns_and_bounds_steep_changes() {
        assert_eq!(tangent(2., -3.), 0.);
        assert_eq!(tangent(0., 100.), 0.);
        assert_eq!(tangent(2., 2.), 2.);
        assert!((0. ..=2.).contains(&tangent(1., 100.)));
        assert!((-2. ..=0.).contains(&tangent(-100., -1.)));
    }
}
