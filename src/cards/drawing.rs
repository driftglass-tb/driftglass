//! What a script draws on a canvas.

use super::value::Value;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{HSTRING, Result as WindowsResult, w};
use windows_numerics::Vector2;

pub const MOST_SHAPES: usize = 5000;
const MOST_POINTS: usize = 20_000;
/// Far outside any canvas.
const FARTHEST: f64 = 100_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Named(super::card::Color),
    Subtle,
    Exact(D2D1_COLOR_F),
}

#[derive(Clone, Debug, PartialEq)]
enum Form {
    Rect(D2D_RECT_F, f32),
    Circle(Vector2, f32),
    /// In degrees, clockwise from the top.
    Arc(Vector2, f32, f32, f32),
    Path(Vec<Vector2>, bool),
    Text { text: String, at: Vector2, size: f32, bold: bool, align: super::card::Align },
    Image(String, D2D_RECT_F),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    form: Form,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    width: f32,
}

fn color(value: &Value) -> Result<Option<Paint>, String> {
    use super::card::Color;
    let Value::Text(text) = value else { return Ok(None) };
    if let Some(hex) = text.strip_prefix('#').filter(|hex| hex.chars().all(|c| c.is_ascii_hexdigit())) {
        let digits: Vec<u32> = hex.chars().filter_map(|c| c.to_digit(16)).collect();
        let parts: Vec<f32> = match digits.len() {
            3 | 4 => digits.iter().map(|digit| (digit * 17) as f32 / 255.0).collect(),
            6 | 8 => digits.chunks(2).map(|pair| (pair[0] * 16 + pair[1]) as f32 / 255.0).collect(),
            _ => return Err(format!("“{text}” isn’t a color.")),
        };
        let a = parts.get(3).copied().unwrap_or(1.0);
        return Ok(Some(Paint::Exact(D2D1_COLOR_F { r: parts[0], g: parts[1], b: parts[2], a })));
    }
    Ok(Some(match text.as_str() {
        "text" => Paint::Named(Color::Default),
        "subtle" => Paint::Subtle,
        "accent" => Paint::Named(Color::Accent),
        "good" => Paint::Named(Color::Good),
        "warning" => Paint::Named(Color::Warning),
        "attention" => Paint::Named(Color::Attention),
        _ => return Err(format!("“{text}” isn’t a color.")),
    }))
}

/// Each is a list: what it is, its numbers, and an object with the rest.
pub fn read(shapes: &Value) -> Result<Vec<Shape>, String> {
    let shapes = shapes.list();
    if shapes.len() > MOST_SHAPES {
        return Err("There are too many shapes on the canvas.".into());
    }
    let mut points = 0;
    shapes.iter().map(|shape| read_shape(shape.list(), &mut points)).collect()
}

fn read_shape(parts: &[Value], points: &mut usize) -> Result<Shape, String> {
    let wrong = || "A shape on the canvas isn’t right.".to_string();
    let number = |value: &Value| {
        value.number().filter(|number| number.abs() <= FARTHEST).map(|number| number as f32).ok_or_else(wrong)
    };
    let (Some(Value::Text(kind)), Some(style @ Value::Object(_))) = (parts.first(), parts.last()) else {
        return Err(wrong());
    };
    let values = &parts[1..parts.len() - 1];
    let numbers = || values.iter().map(number).collect::<Result<Vec<f32>, _>>();
    let option = |name: &str, default: f32| match style.get(name) {
        Value::Null => Ok(default),
        value => number(value).map(|number| number.max(0.0)),
    };
    let form = match (kind.as_str(), values) {
        ("rect", _) => match numbers()?[..] {
            [x, y, width, height] => {
                let area = D2D_RECT_F { left: x, top: y, right: x + width.max(0.0), bottom: y + height.max(0.0) };
                Form::Rect(area, option("radius", 0.0)?)
            }
            _ => return Err(wrong()),
        },
        ("circle", _) => match numbers()?[..] {
            [x, y, radius] => Form::Circle(Vector2 { X: x, Y: y }, radius.max(0.0)),
            _ => return Err(wrong()),
        },
        ("arc", _) => match numbers()?[..] {
            [x, y, radius, from, to] => Form::Arc(Vector2 { X: x, Y: y }, radius.max(0.0), from, to),
            _ => return Err(wrong()),
        },
        ("path", [Value::List(numbers)]) => {
            let all: Vec<f32> = numbers.iter().map(number).collect::<Result<_, _>>()?;
            *points += all.len() / 2;
            if all.len() < 4 || !all.len().is_multiple_of(2) || *points > MOST_POINTS {
                return Err(wrong());
            }
            let all = all.chunks(2).map(|pair| Vector2 { X: pair[0], Y: pair[1] }).collect();
            Form::Path(all, style.get("closed").is_true() || *style.get("fill") != Value::Null)
        }
        ("text", [Value::Text(text), x, y]) => Form::Text {
            text: text.clone(),
            at: Vector2 { X: number(x)?, Y: number(y)? },
            size: option("size", 13.0)?.clamp(1.0, 500.0),
            bold: style.get("bold").is_true(),
            align: super::card::align(style.get("align")),
        },
        ("image", [Value::Text(name), x, y, width, height]) => {
            let (x, y) = (number(x)?, number(y)?);
            let (right, bottom) = (x + number(width)?.max(0.0), y + number(height)?.max(0.0));
            Form::Image(name.clone(), D2D_RECT_F { left: x, top: y, right, bottom })
        }
        _ => return Err(wrong()),
    };
    let (mut fill, stroke) = (color(style.get("fill"))?, color(style.get("stroke"))?);
    if fill.is_none() && (stroke.is_none() || matches!(form, Form::Text { .. })) {
        // Something has to be seen.
        fill = Some(Paint::Named(super::card::Color::Default));
    }
    Ok(Shape { form, fill, stroke, width: option("width", 1.5)?.min(1000.0) })
}

pub fn paint(
    render: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    (factory, write): (&ID2D1Factory, &IDWriteFactory),
    shapes: &[Shape],
    images: &HashMap<String, ID2D1Bitmap>,
    color: impl Fn(Paint) -> D2D1_COLOR_F,
) -> WindowsResult<()> {
    unsafe {
        let round = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            ..Default::default()
        };
        let round = factory.CreateStrokeStyle(&round, None)?;
        for Shape { form, fill, stroke, width } in shapes {
            if let Form::Image(name, area) = form {
                if let Some(image) = images.get(name) {
                    render.DrawBitmap(image, Some(area), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                continue;
            }
            let geometry: Option<ID2D1Geometry> = match form {
                Form::Arc(center, radius, from, to) if (to - from).abs() < 360.0 => {
                    Some(arc(factory, *center, *radius, *from, *to, fill.is_some())?.into())
                }
                // A line of two points has a quicker way.
                Form::Path(points, closed) if points.len() > 2 => {
                    let path = factory.CreatePathGeometry()?;
                    let sink = path.Open()?;
                    let begin = if fill.is_some() { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
                    sink.BeginFigure(points[0], begin);
                    sink.AddLines(&points[1..]);
                    sink.EndFigure(if *closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
                    sink.Close()?;
                    Some(path.into())
                }
                _ => None,
            };
            for (paint, is_fill) in [(fill, true), (stroke, false)] {
                let Some(paint) = paint else { continue };
                brush.SetColor(&color(*paint));
                match (form, &geometry) {
                    (_, Some(geometry)) if is_fill => render.FillGeometry(geometry, brush, None),
                    (_, Some(geometry)) => render.DrawGeometry(geometry, brush, *width, &round),
                    (Form::Rect(rect, radius), _) => {
                        let shape = D2D1_ROUNDED_RECT { rect: *rect, radiusX: *radius, radiusY: *radius };
                        if is_fill {
                            render.FillRoundedRectangle(&shape, brush);
                        } else {
                            render.DrawRoundedRectangle(&shape, brush, *width, None);
                        }
                    }
                    (Form::Circle(center, radius) | Form::Arc(center, radius, ..), _) => {
                        let shape = D2D1_ELLIPSE { point: *center, radiusX: *radius, radiusY: *radius };
                        if is_fill {
                            render.FillEllipse(&shape, brush);
                        } else {
                            render.DrawEllipse(&shape, brush, *width, None);
                        }
                    }
                    (Form::Path(points, _), _) => render.DrawLine(points[0], points[1], brush, *width, &round),
                    (Form::Text { text, at, size, bold, align }, _) if is_fill => {
                        use super::card::Align;
                        let weight = if *bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                        let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
                        let format =
                            write.CreateTextFormat(w!("Segoe UI"), None, weight, style, stretch, *size, w!(""))?;
                        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                        let layout = write.CreateTextLayout(&HSTRING::from(text), &format, 0.0, 0.0)?;
                        let mut box_ = DWRITE_TEXT_METRICS::default();
                        layout.GetMetrics(&mut box_)?;
                        // `at` is the middle of its height, and its left, middle or right.
                        let part = match align {
                            Align::Left => 0.0,
                            Align::Center => 0.5,
                            Align::Right => 1.0,
                        };
                        let at = Vector2 {
                            X: at.X - box_.widthIncludingTrailingWhitespace * part,
                            Y: at.Y - box_.height / 2.0,
                        };
                        render.DrawTextLayout(at, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn arc(
    factory: &ID2D1Factory,
    center: Vector2,
    radius: f32,
    from: f32,
    to: f32,
    is_filled: bool,
) -> WindowsResult<ID2D1PathGeometry> {
    let at = |degrees: f32| {
        let angle = degrees.to_radians();
        Vector2 { X: center.X + radius * angle.sin(), Y: center.Y - radius * angle.cos() }
    };
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        // Filled, it's a slice of the circle.
        if is_filled {
            sink.BeginFigure(center, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&[at(from)]);
        } else {
            sink.BeginFigure(at(from), D2D1_FIGURE_BEGIN_HOLLOW);
        }
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: at(to),
            size: D2D_SIZE_F { width: radius, height: radius },
            rotationAngle: 0.0,
            sweepDirection: if to >= from { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
            arcSize: if (to - from).abs() > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(if is_filled { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        sink.Close()?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(json: &str) -> Result<Vec<Shape>, String> {
        read(&Value::parse(json).unwrap())
    }

    #[test]
    fn reads_shapes() {
        let all = r##"[["rect",0,0,10,10,{"fill":"#fff8","radius":3}],["circle",5,5,2,{}],["arc",5,5,2,0,90,{"stroke":"accent"}],
            ["path",[0,0,5,5],{"stroke":"#102030"}],["text","hi",1,2,{"align":"center"}],["image","a.png",0,0,5,5,{}]]"##;
        let all = shapes(all).unwrap();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].fill, Some(Paint::Exact(D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 136.0 / 255.0 })));
        assert!(all[1].fill.is_some() && all[2].fill.is_none() && all[4].fill.is_some());
    }

    #[test]
    fn refuses_what_is_wrong() {
        for json in [
            r#"[["rect",0,0,10,{}]]"#,
            r#"[["rect",0,0,10,1e9,{}]]"#,
            r#"[["rect",0,0,10,null,{}]]"#,
            r#"[["blob",{}]]"#,
            r#"[["image",5,0,0,5,5,{}]]"#,
            r#"[["image","a.png",0,0,5,{}]]"#,
            r#"[["circle",0,0,1]]"#,
            r#"[["path",[0,0,5],{}]]"#,
            r#"[["circle",0,0,1,{"fill":"red"}]]"#,
            r##"[["circle",0,0,1,{"fill":"#12"}]]"##,
            "[5]",
        ] {
            assert!(shapes(json).is_err(), "{json}");
        }
        assert!(shapes(&format!("[{}]", vec!["[\"circle\",0,0,1,{}]"; MOST_SHAPES + 1].join(","))).is_err());
    }
}
