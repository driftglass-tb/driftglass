//! The accent colour from Windows' personalisation settings.

use windows::UI::Color;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accent {
    r: u8,
    g: u8,
    b: u8,
}

impl Accent {
    /// The lighter shade that Windows itself uses on dark backgrounds.
    pub fn load() -> Self {
        UISettings::new()
            .and_then(|settings| settings.GetColorValue(UIColorType::AccentLight2))
            .map_or(Self { r: 0x60, g: 0xCD, b: 0xFF }, |Color { R: r, G: g, B: b, .. }| Self { r, g, b })
    }

    pub fn color(self) -> D2D1_COLOR_F {
        let part = |value: u8| value as f32 / 255.0;
        D2D1_COLOR_F { r: part(self.r), g: part(self.g), b: part(self.b), a: 1.0 }
    }

    /// For text on top of it: black or white, whichever stands out more.
    fn is_light(self) -> bool {
        let linear = |value: u8| (value as f32 / 255.0).powf(2.2);
        let luminance = 0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b);
        luminance > 0.18 // where both have the same contrast
    }

    pub fn text_color(self) -> D2D1_COLOR_F {
        let level = if self.is_light() { 0.07 } else { 1.0 };
        D2D1_COLOR_F { r: level, g: level, b: level, a: 1.0 }
    }

    /// As CSS variables.
    pub fn css(self) -> String {
        let Self { r, g, b } = self;
        let text = if self.is_light() { "#121212" } else { "#ffffff" };
        format!("--accent: #{r:02x}{g:02x}{b:02x}; --on-accent: {text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stands_out_on_any_accent() {
        let css = |r, g, b| Accent { r, g, b }.css();
        assert_eq!(css(0xFF, 0xD5, 0x2A), "--accent: #ffd52a; --on-accent: #121212");
        assert_eq!(css(0x10, 0x20, 0x80), "--accent: #102080; --on-accent: #ffffff");
    }
}
