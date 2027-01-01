use crate::config::WidgetStyle;
use crate::model::AlertLevel;
use crate::ui::layout::{
    MenuBarLayout, MenuBarSegment, MINI_BAR_WIDTH, SEGMENT_PAD_X, SPARKLINE_WIDTH, WIDGET_GAP,
};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, ClassType};
use objc2_app_kit::{
    NSBezierPath, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName,
    NSFontWeightMedium, NSForegroundColorAttributeName, NSGradient, NSGraphicsContext, NSImage,
    NSLineCapStyle, NSLineJoinStyle, NSStringDrawing,
};
use objc2_foundation::{
    NSAttributedStringKey, NSDictionary, NSPoint, NSRect, NSSize as CGSize, NSString,
};
use std::ptr;
use std::time::Duration;

const MENU_BAR_HEIGHT: f64 = 22.0;
const MINI_BAR_HEIGHT: f64 = 4.0;
const SPARKLINE_HEIGHT: f64 = 12.0;
const MENU_BAR_FONT_SIZE: f64 = 11.0;

/// RGBA color in sRGB space with components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// Formats a chart time span into a compact display label (e.g. `~45s`, `~1m`, `~2m`).
pub fn format_time_span_label(span: Duration) -> String {
    let secs = span.as_secs();
    if secs == 0 {
        "—".to_string()
    } else if secs < 60 {
        format!("~{secs}s")
    } else if secs % 60 == 0 {
        format!("~{}m", secs / 60)
    } else {
        format!("~{}m{}s", secs / 60, secs % 60)
    }
}

/// Renders the menu bar layout into a crisp Retina-backed `NSImage`.
pub fn render_menu_bar_image(
    layout: &MenuBarLayout,
    dark_mode: bool,
    scale: f64,
) -> Retained<NSImage> {
    let width = sanitize_dim(layout.total_width);
    render_retina_image(width, MENU_BAR_HEIGHT, scale, || {
        let fg = foreground_color(dark_mode);
        let track = track_color(dark_mode);
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(
            MENU_BAR_FONT_SIZE,
            unsafe { NSFontWeightMedium },
        );

        for segment in &layout.segments {
            if segment.module.is_none() {
                draw_brand_icon(segment.x, segment.width, MENU_BAR_HEIGHT, &fg);
                continue;
            }
            let accent = match segment.alert {
                AlertLevel::Normal => fg.clone(),
                level => alert_color(level, dark_mode),
            };
            draw_menu_bar_segment(segment, &font, &accent, &track);
        }
    })
}

/// Renders a popover time-series chart into a crisp Retina-backed `NSImage`.
pub fn render_chart_image(
    primary: &[f32],
    secondary: Option<&[f32]>,
    size: CGSize,
    scale: f64,
    dark_mode: bool,
    primary_color: ChartColor,
    secondary_color: Option<ChartColor>,
) -> Retained<NSImage> {
    let width = sanitize_dim(size.width);
    let height = sanitize_dim(size.height);

    render_retina_image(width, height, scale, || {
        let pad_x = 1.0_f64.min(width * 0.05);
        let pad_y = 3.0_f64.min(height * 0.1);
        let plot_w = (width - pad_x * 2.0).max(1.0);
        let plot_h = (height - pad_y * 2.0).max(1.0);
        let plot_rect = NSRect::new(NSPoint::new(pad_x, pad_y), CGSize::new(plot_w, plot_h));

        draw_guide_lines(plot_rect, dark_mode);

        let y_max = match secondary {
            Some(sec) => {
                let peak = primary
                    .iter()
                    .chain(sec.iter())
                    .copied()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .fold(0.0_f64, |acc, v| acc.max(v as f64));
                (peak * 1.15).max(1.0)
            }
            None => 100.0,
        };

        if let Some(sec) = secondary {
            let sec_color = secondary_color.unwrap_or(ChartColor {
                r: 0.55,
                g: 0.62,
                b: 0.72,
                a: 0.9,
            });
            draw_chart_series(sec, y_max, plot_rect, sec_color, 0.18);
        }
        draw_chart_series(primary, y_max, plot_rect, primary_color, 0.28);
    })
}

struct GraphicsStateGuard {
    prev: Option<Retained<NSGraphicsContext>>,
}

impl GraphicsStateGuard {
    fn enter(ctx: &NSGraphicsContext) -> Self {
        let prev = NSGraphicsContext::currentContext();
        NSGraphicsContext::setCurrentContext(Some(ctx));
        NSGraphicsContext::saveGraphicsState_class();
        Self { prev }
    }
}

impl Drop for GraphicsStateGuard {
    fn drop(&mut self) {
        NSGraphicsContext::restoreGraphicsState_class();
        NSGraphicsContext::setCurrentContext(self.prev.as_deref());
    }
}

fn render_retina_image(
    width: f64,
    height: f64,
    scale: f64,
    draw: impl FnOnce(),
) -> Retained<NSImage> {
    let s = sanitize_scale(scale);
    let logical_size = CGSize::new(width, height);
    let px_w = (width * s).round().max(1.0) as isize;
    let px_h = (height * s).round().max(1.0) as isize;

    autoreleasepool(|_| {
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                ptr::null_mut(),
                px_w,
                px_h,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }
        .expect("allocate NSBitmapImageRep");
        rep.setSize(logical_size);

        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)
            .expect("create NSGraphicsContext for bitmap");
        {
            let _guard = GraphicsStateGuard::enter(&ctx);
            ctx.setShouldAntialias(true);
            draw();
        }

        let image = NSImage::initWithSize(NSImage::alloc(), logical_size);
        image.addRepresentation(rep.as_super());
        image
    })
}

fn draw_menu_bar_segment(
    segment: &MenuBarSegment,
    font: &NSFont,
    accent: &NSColor,
    track: &NSColor,
) {
    let text = NSString::from_str(&segment.text);
    let keys: [&NSAttributedStringKey; 2] =
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let font_obj: &AnyObject = font.as_super().as_super();
    let color_obj: &AnyObject = accent.as_super().as_super();
    let attrs = NSDictionary::<NSAttributedStringKey, AnyObject>::from_slices(
        &keys,
        &[font_obj, color_obj],
    );

    let text_size = unsafe { text.sizeWithAttributes(Some(&attrs)) };
    let text_x = match segment.style {
        WidgetStyle::Label => segment.x + (segment.width - text_size.width) * 0.5,
        WidgetStyle::MiniBar | WidgetStyle::Sparkline | WidgetStyle::Combined => {
            segment.x + SEGMENT_PAD_X
        }
    }
    .max(segment.x + 1.0);
    let text_y = snap_half((MENU_BAR_HEIGHT - text_size.height) * 0.5);
    unsafe {
        text.drawAtPoint_withAttributes(NSPoint::new(text_x, text_y), Some(&attrs));
    }

    let right_edge = segment.x + segment.width - SEGMENT_PAD_X;
    match segment.style {
        WidgetStyle::Label => {}
        WidgetStyle::MiniBar => {
            let bar_x = right_edge - MINI_BAR_WIDTH;
            draw_mini_bar(bar_x, segment.mini_value, accent, track);
        }
        WidgetStyle::Sparkline => {
            let spark_x = right_edge - SPARKLINE_WIDTH;
            draw_sparkline(spark_x, &segment.sparkline, accent, track);
        }
        WidgetStyle::Combined => {
            let spark_x = right_edge - SPARKLINE_WIDTH;
            let bar_x = spark_x - WIDGET_GAP - MINI_BAR_WIDTH;
            draw_mini_bar(bar_x, segment.mini_value, accent, track);
            draw_sparkline(spark_x, &segment.sparkline, accent, track);
        }
    }
}

fn draw_mini_bar(x: f64, value: Option<f32>, accent: &NSColor, track: &NSColor) {
    let y = (MENU_BAR_HEIGHT - MINI_BAR_HEIGHT) * 0.5;
    let radius = MINI_BAR_HEIGHT * 0.5;
    let track_rect = NSRect::new(NSPoint::new(x, y), CGSize::new(MINI_BAR_WIDTH, MINI_BAR_HEIGHT));
    track.setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track_rect, radius, radius).fill();

    if let Some(raw) = value.filter(|v| v.is_finite() && *v > 0.0) {
        let ratio = (raw as f64 / 100.0).clamp(0.0, 1.0);
        let fill_w = (MINI_BAR_WIDTH * ratio).max(2.0);
        let fill_r = (fill_w * 0.5).min(radius);
        let fill_rect = NSRect::new(NSPoint::new(x, y), CGSize::new(fill_w, MINI_BAR_HEIGHT));
        accent.setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(fill_rect, fill_r, fill_r).fill();
    }
}

fn draw_sparkline(x: f64, samples: &[f32], accent: &NSColor, track: &NSColor) {
    let y = (MENU_BAR_HEIGHT - SPARKLINE_HEIGHT) * 0.5;
    if samples.is_empty() {
        let baseline = NSBezierPath::bezierPath();
        baseline.moveToPoint(NSPoint::new(x, y + 1.0));
        baseline.lineToPoint(NSPoint::new(x + SPARKLINE_WIDTH, y + 1.0));
        baseline.setLineWidth(1.0);
        baseline.setLineCapStyle(NSLineCapStyle::Round);
        track.setStroke();
        baseline.stroke();
        return;
    }

    if samples.len() == 1 {
        let ratio = clamp_unit(samples[0], 100.0);
        let dot_r = 1.25;
        let cy = y + 1.0 + ratio * (SPARKLINE_HEIGHT - 2.0);
        let cx = x + SPARKLINE_WIDTH - dot_r;
        let dot = NSRect::new(
            NSPoint::new(cx - dot_r, cy - dot_r),
            CGSize::new(dot_r * 2.0, dot_r * 2.0),
        );
        accent.setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(dot, dot_r, dot_r).fill();
        return;
    }

    let pts = map_points(samples, 100.0, x, y + 1.0, SPARKLINE_WIDTH, SPARKLINE_HEIGHT - 2.0);
    let path = build_smooth_path(&pts);
    path.setLineWidth(1.25);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    accent.setStroke();
    path.stroke();
}

fn draw_brand_icon(seg_x: f64, seg_width: f64, height: f64, fg: &NSColor) {
    const BAR_W: f64 = 2.2;
    const BAR_GAP: f64 = 2.0;
    const HEIGHTS: [f64; 3] = [5.5, 9.0, 12.5];
    let total_w = BAR_W * 3.0 + BAR_GAP * 2.0;
    let start_x = seg_x + (seg_width - total_w) * 0.5;
    let base_y = (height - 12.5) * 0.5;

    // Mirror the AppIcon.icns motif: 3 ascending rounded bars + subtle curved pulse line.
    fg.colorWithAlphaComponent(0.62).setFill();
    for (idx, bar_h) in HEIGHTS.iter().enumerate() {
        let bx = start_x + idx as f64 * (BAR_W + BAR_GAP);
        let rect = NSRect::new(NSPoint::new(bx, base_y), CGSize::new(BAR_W, *bar_h));
        let radius = BAR_W * 0.5;
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius).fill();
    }

    let curve = NSBezierPath::bezierPath();
    let x0 = start_x - 1.2;
    let y0 = base_y + 2.8;
    let x1 = start_x + total_w + 1.2;
    let y1 = base_y + 8.8;
    curve.moveToPoint(NSPoint::new(x0, y0));
    curve.curveToPoint_controlPoint1_controlPoint2(
        NSPoint::new(x1, y1),
        NSPoint::new(start_x + total_w * 0.42, base_y + 1.8),
        NSPoint::new(start_x + total_w * 0.56, base_y + 10.0),
    );
    curve.setLineWidth(1.35);
    curve.setLineCapStyle(NSLineCapStyle::Round);
    fg.setStroke();
    curve.stroke();
}

fn draw_guide_lines(plot: NSRect, dark_mode: bool) {
    let color = if dark_mode {
        srgb(1.0, 1.0, 1.0, 0.10)
    } else {
        srgb(0.0, 0.0, 0.0, 0.09)
    };
    color.setStroke();

    for frac in [0.5_f64, 1.0_f64] {
        let y = snap_half(plot.origin.y + plot.size.height * frac);
        let line = NSBezierPath::bezierPath();
        line.moveToPoint(NSPoint::new(plot.origin.x, y));
        line.lineToPoint(NSPoint::new(plot.origin.x + plot.size.width, y));
        line.setLineWidth(0.75);
        line.stroke();
    }
}

fn draw_chart_series(
    samples: &[f32],
    y_max: f64,
    plot: NSRect,
    color: ChartColor,
    fill_alpha_factor: f64,
) {
    if samples.is_empty() {
        return;
    }

    let stroke_color = srgb(color.r, color.g, color.b, color.a);
    if samples.len() == 1 {
        let ratio = clamp_unit(samples[0], y_max);
        let dot_r = 2.5;
        let cx = plot.origin.x + plot.size.width * 0.5;
        let cy = plot.origin.y + ratio * plot.size.height;
        let dot = NSRect::new(
            NSPoint::new(cx - dot_r, cy - dot_r),
            CGSize::new(dot_r * 2.0, dot_r * 2.0),
        );
        stroke_color.setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(dot, dot_r, dot_r).fill();
        return;
    }

    let pts = map_points(
        samples,
        y_max,
        plot.origin.x,
        plot.origin.y,
        plot.size.width,
        plot.size.height,
    );
    let line_path = build_smooth_path(&pts);

    let fill_path = build_smooth_path(&pts);
    let first = pts[0];
    let last = pts[pts.len() - 1];
    fill_path.lineToPoint(NSPoint::new(last.x, plot.origin.y));
    fill_path.lineToPoint(NSPoint::new(first.x, plot.origin.y));
    fill_path.closePath();

    let top = srgb(
        color.r,
        color.g,
        color.b,
        (color.a * fill_alpha_factor).clamp(0.0, 1.0),
    );
    let bottom = srgb(color.r, color.g, color.b, 0.0);
    if let Some(gradient) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &top, &bottom) {
        gradient.drawInBezierPath_angle(&fill_path, -90.0);
    }

    line_path.setLineWidth(1.5);
    line_path.setLineCapStyle(NSLineCapStyle::Round);
    line_path.setLineJoinStyle(NSLineJoinStyle::Round);
    stroke_color.setStroke();
    line_path.stroke();
}

fn map_points(samples: &[f32], y_max: f64, x0: f64, y0: f64, w: f64, h: f64) -> Vec<NSPoint> {
    let denom = (samples.len() - 1) as f64;
    samples
        .iter()
        .enumerate()
        .map(|(i, &val)| {
            let x = x0 + (i as f64 / denom) * w;
            let y = y0 + clamp_unit(val, y_max) * h;
            NSPoint::new(x, y)
        })
        .collect()
}

fn build_smooth_path(points: &[NSPoint]) -> Retained<NSBezierPath> {
    let path = NSBezierPath::bezierPath();
    if let Some(&first) = points.first() {
        path.moveToPoint(first);
        for pair in points.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            let mid_x = (p0.x + p1.x) * 0.5;
            path.curveToPoint_controlPoint1_controlPoint2(
                p1,
                NSPoint::new(mid_x, p0.y),
                NSPoint::new(mid_x, p1.y),
            );
        }
    }
    path
}

fn foreground_color(dark_mode: bool) -> Retained<NSColor> {
    if dark_mode {
        srgb(1.0, 1.0, 1.0, 0.92)
    } else {
        srgb(0.08, 0.08, 0.10, 0.90)
    }
}

fn track_color(dark_mode: bool) -> Retained<NSColor> {
    if dark_mode {
        srgb(1.0, 1.0, 1.0, 0.22)
    } else {
        srgb(0.0, 0.0, 0.0, 0.16)
    }
}

fn alert_color(level: AlertLevel, dark_mode: bool) -> Retained<NSColor> {
    match (level, dark_mode) {
        (AlertLevel::Warning, true) => srgb(1.0, 0.72, 0.20, 0.98),
        (AlertLevel::Warning, false) => srgb(0.85, 0.48, 0.02, 0.98),
        (AlertLevel::Critical, true) => srgb(1.0, 0.36, 0.33, 0.98),
        (AlertLevel::Critical, false) => srgb(0.84, 0.18, 0.16, 0.98),
        (AlertLevel::Normal, _) => foreground_color(dark_mode),
    }
}

fn srgb(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        a.clamp(0.0, 1.0),
    )
}

fn clamp_unit(value: f32, max: f64) -> f64 {
    if !value.is_finite() || max <= 0.0 {
        return 0.0;
    }
    (value as f64 / max).clamp(0.0, 1.0)
}

fn sanitize_dim(dim: f64) -> f64 {
    if dim.is_finite() {
        dim.max(1.0)
    } else {
        1.0
    }
}

fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        2.0
    }
}

fn snap_half(value: f64) -> f64 {
    (value * 2.0).round() * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WidgetStyle;
    use crate::model::{AlertLevel, ModuleId};
    use crate::ui::layout::MenuBarSegment;

    fn sample_layout() -> MenuBarLayout {
        MenuBarLayout {
            total_width: 148.0,
            segments: vec![
                MenuBarSegment {
                    module: Some(ModuleId::Cpu),
                    x: 0.0,
                    width: 82.0,
                    text: "CPU 42%".to_string(),
                    style: WidgetStyle::MiniBar,
                    alert: AlertLevel::Normal,
                    mini_value: Some(42.0),
                    sparkline: Vec::new(),
                },
                MenuBarSegment {
                    module: Some(ModuleId::Ram),
                    x: 82.0,
                    width: 40.0,
                    text: "RAM 85%".to_string(),
                    style: WidgetStyle::Sparkline,
                    alert: AlertLevel::Warning,
                    mini_value: None,
                    sparkline: vec![50.0, 62.0, 78.0, 85.0],
                },
                MenuBarSegment {
                    module: None,
                    x: 122.0,
                    width: 26.0,
                    text: "MS".to_string(),
                    style: WidgetStyle::Label,
                    alert: AlertLevel::Normal,
                    mini_value: None,
                    sparkline: Vec::new(),
                },
            ],
            render_key: 1,
        }
    }

    #[test]
    fn format_time_span_label_formats_seconds_and_minutes() {
        assert_eq!(format_time_span_label(Duration::from_secs(0)), "—");
        assert_eq!(format_time_span_label(Duration::from_secs(45)), "~45s");
        assert_eq!(format_time_span_label(Duration::from_secs(60)), "~1m");
        assert_eq!(format_time_span_label(Duration::from_secs(120)), "~2m");
        assert_eq!(format_time_span_label(Duration::from_secs(90)), "~1m30s");
    }

    #[test]
    fn render_menu_bar_image_produces_2x_backing_size() {
        let layout = sample_layout();
        let image = render_menu_bar_image(&layout, true, 2.0);
        assert!((image.size().width - layout.total_width).abs() < 1e-6);
        let reps = image.representations();
        assert_eq!(reps.len(), 1);
        let rep = reps.objectAtIndex(0);
        assert_eq!(rep.pixelsWide(), (layout.total_width * 2.0).round() as isize);
        assert_eq!(rep.pixelsHigh(), (image.size().height * 2.0).round() as isize);
    }

    #[test]
    fn render_chart_image_handles_empty_single_and_60_samples() {
        let size = CGSize::new(260.0, 84.0);
        let primary_color = ChartColor {
            r: 0.25,
            g: 0.65,
            b: 1.0,
            a: 1.0,
        };
        let secondary_color = ChartColor {
            r: 0.35,
            g: 0.85,
            b: 0.55,
            a: 1.0,
        };
        let sixty: Vec<f32> = (0..60).map(|i| (i as f32 * 1.6).min(100.0)).collect();
        let disk_read: Vec<f32> = (0..60).map(|i| i as f32 * 3.5).collect();
        let disk_write: Vec<f32> = (0..60).map(|i| (59 - i) as f32 * 1.8).collect();

        for (primary, secondary, sec_color) in [
            (&[][..], None, None),
            (&[42.0][..], None, None),
            (&sixty[..], None, None),
            (&disk_read[..], Some(&disk_write[..]), Some(secondary_color)),
        ] {
            let image = render_chart_image(
                primary,
                secondary,
                size,
                2.0,
                true,
                primary_color,
                sec_color,
            );
            assert!((image.size().width - size.width).abs() < 1e-6);
            assert!((image.size().height - size.height).abs() < 1e-6);
            let reps = image.representations();
            assert_eq!(reps.len(), 1);
            let rep = reps.objectAtIndex(0);
            assert_eq!(rep.pixelsWide(), (size.width * 2.0).round() as isize);
            assert_eq!(rep.pixelsHigh(), (size.height * 2.0).round() as isize);
        }
    }
}
