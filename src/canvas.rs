//! Drawing basics shared by everything we draw ourselves.

use crate::surface::Surface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

pub const TEXT: D2D1_COLOR_F = grey(1.0, 1.0);
pub const ACCENT: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.38, g: 0.80, b: 1.0, a: 1.0 };
/// Over frosted glass. Dark enough for white text when there's white behind it.
pub const GLASS_TINT: D2D1_COLOR_F = grey(0.09, 0.62);
/// The same without glass.
pub const SOLID_TINT: D2D1_COLOR_F = grey(0.11, 0.94);
pub const EDGE_LINE: D2D1_COLOR_F = grey(1.0, 0.16);

pub const fn grey(level: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: level, g: level, b: level, a }
}

/// Something to draw on. Lengths are in DIPs.
pub struct Target {
    pub render: ID2D1DCRenderTarget,
    pub brush: ID2D1SolidColorBrush,
}

pub fn create_factory() -> Result<ID2D1Factory> {
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

/// One line of vertically centred text.
pub fn text_format(
    write: &IDWriteFactory,
    font: PCWSTR,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = write.CreateTextFormat(
            font,
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!(""),
        )?;
        format.SetTextAlignment(align)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(format)
    }
}

impl Target {
    pub fn new(factory: &ID2D1Factory) -> Result<Self> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            // Drawing on the CPU avoids loading the GPU driver, which would
            // take far more memory than the rest of the app.
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        unsafe {
            let render = factory.CreateDCRenderTarget(&properties)?;
            // The default, ClearType, needs an opaque background.
            render.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = render.CreateSolidColorBrush(&TEXT, None)?;
            Ok(Self { render, brush })
        }
    }

    /// Runs `paint` on an empty `surface`.
    pub fn paint(&self, surface: &Surface, dpi: f32, paint: impl FnOnce(&Self)) -> Result<()> {
        unsafe {
            let area = RECT { left: 0, top: 0, right: surface.width, bottom: surface.height };
            self.render.BindDC(surface.dc, &area)?;
            self.render.SetDpi(dpi, dpi);
            self.render.BeginDraw();
            self.render.Clear(Some(&grey(0.0, 0.0)));
            paint(self);
            self.render.EndDraw(None, None)
        }
    }

    /// Part of a circle, clockwise from the top. `part` is from 0 to 1.
    pub fn arc(
        &self,
        factory: &ID2D1Factory,
        center: Vector2,
        radius: f32,
        part: f32,
        width: f32,
        color: &D2D1_COLOR_F,
    ) -> Result<()> {
        unsafe {
            self.brush.SetColor(color);
            if part >= 0.999 {
                let circle = D2D1_ELLIPSE { point: center, radiusX: radius, radiusY: radius };
                self.render.DrawEllipse(&circle, &self.brush, width, None);
                return Ok(());
            }
            let angle = part.max(0.0) * std::f32::consts::TAU;
            let path = factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(
                Vector2 { X: center.X, Y: center.Y - radius },
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2 {
                    X: center.X + radius * angle.sin(),
                    Y: center.Y - radius * angle.cos(),
                },
                size: D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if part > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let round = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            let style = factory.CreateStrokeStyle(&round, None)?;
            self.render.DrawGeometry(&path, &self.brush, width, &style);
            Ok(())
        }
    }

    pub fn fill(&self, rect: D2D_RECT_F, radius: f32, color: &D2D1_COLOR_F) {
        let shape = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(color);
            self.render.FillRoundedRectangle(&shape, &self.brush);
        }
    }

    pub fn outline(&self, area: D2D_RECT_F, radius: f32, color: &D2D1_COLOR_F) {
        // Half a pixel in, so the one-pixel line lands inside the shape.
        let rect = inset(area, 0.5);
        let shape = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(color);
            self.render.DrawRoundedRectangle(&shape, &self.brush, 1.0, None);
        }
    }

    pub fn text(&self, text: &str, format: &IDWriteTextFormat, area: D2D_RECT_F) {
        self.colored_text(text, format, area, &TEXT);
    }

    pub fn colored_text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        area: D2D_RECT_F,
        color: &D2D1_COLOR_F,
    ) {
        unsafe {
            self.brush.SetColor(color);
            self.render.DrawText(
                &HSTRING::from(text),
                format,
                &area,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

pub fn inset(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    rect(r.left + by, r.top + by, r.right - by, r.bottom - by)
}
