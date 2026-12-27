//! Sums and conversions typed into the start menu.

/// The answer, if it's a sum or a conversion.
pub fn answer(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('=').to_lowercase();
    convert(&text).or_else(|| sum(&text))
}

// ---------------------------------------------------------------- sums

fn sum(text: &str) -> Option<String> {
    // Just a number isn't worth answering, and neither is a word.
    let has_operator = text.chars().skip(1).any(|c| "+-*/^%×÷x(".contains(c));
    let has_digit = text.chars().any(|c| c.is_ascii_digit()) || text.contains("pi");
    if !has_operator || !has_digit {
        return None;
    }
    let mut parser = Parser { rest: text.replace(" of ", "*").chars().collect::<Vec<_>>(), at: 0 };
    let value = parser.sum()?;
    parser.skip_spaces();
    (parser.at == parser.rest.len() && value.is_finite()).then(|| format(value))
}

struct Parser {
    rest: Vec<char>,
    at: usize,
}

impl Parser {
    fn skip_spaces(&mut self) {
        while self.rest.get(self.at) == Some(&' ') {
            self.at += 1;
        }
    }
    fn next_is(&mut self, options: &str) -> Option<char> {
        self.skip_spaces();
        let next = *self.rest.get(self.at).filter(|c| options.contains(**c))?;
        self.at += 1;
        Some(next)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(operator) = self.next_is("+-−") {
            let other = self.product()?;
            value = if operator == '+' { value + other } else { value - other };
        }
        Some(value)
    }
    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        while let Some(operator) = self.next_is("*×x/÷") {
            let other = self.signed()?;
            value = if "/÷".contains(operator) { value / other } else { value * other };
        }
        Some(value)
    }
    fn signed(&mut self) -> Option<f64> {
        if self.next_is("-−").is_some() { Some(-self.signed()?) } else { self.power() }
    }
    fn power(&mut self) -> Option<f64> {
        let value = self.single()?;
        // From the right: 2^3^2 is 2^9.
        if self.next_is("^").is_some() { Some(value.powf(self.signed()?)) } else { Some(value) }
    }
    /// A number, something in brackets or a function, maybe with % after it.
    fn single(&mut self) -> Option<f64> {
        let mut value = if self.next_is("(").is_some() {
            let inside = self.sum()?;
            self.next_is(")")?;
            inside
        } else {
            self.word().or_else(|| self.number())?
        };
        while self.next_is("%").is_some() {
            value /= 100.0;
        }
        Some(value)
    }
    fn word(&mut self) -> Option<f64> {
        self.skip_spaces();
        let start = self.at;
        let word: String = self.rest[start..].iter().take_while(|c| c.is_ascii_alphabetic()).collect();
        self.at += word.len();
        let value = match word.as_str() {
            "pi" => Some(std::f64::consts::PI),
            "sqrt" => self.single().map(f64::sqrt),
            "sin" => self.single().map(|degrees| degrees.to_radians().sin()),
            "cos" => self.single().map(|degrees| degrees.to_radians().cos()),
            "tan" => self.single().map(|degrees| degrees.to_radians().tan()),
            _ => None,
        };
        if value.is_none() {
            self.at = start;
        }
        value
    }
    fn number(&mut self) -> Option<f64> {
        self.skip_spaces();
        let digits: String =
            self.rest[self.at..].iter().take_while(|c| c.is_ascii_digit() || ".,".contains(**c)).collect();
        self.at += digits.len();
        digits.replace(',', "").parse().ok()
    }
}

/// Without the noise at the end that computers add, such as in 0.1+0.2.
fn format(value: f64) -> String {
    if value != 0.0 && !(1e-6..1e15).contains(&value.abs()) {
        return format!("{value:.6e}");
    }
    let digits = value.abs().max(1.0).log10() as usize;
    let text = format!("{value:.*}", 11usize.saturating_sub(digits).min(10));
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.to_string() }
}

// ---------------------------------------------------------------- conversions

/// Names, the first of which is shown, what it measures, and how much of the basic unit
/// it is.
type Unit = (&'static [&'static str], &'static str, f64);
const UNITS: &[Unit] = &[
    (&["mm", "millimetre", "millimeter"], "length", 0.001),
    (&["cm", "centimetre", "centimeter"], "length", 0.01),
    (&["m", "metre", "meter"], "length", 1.0),
    (&["km", "kilometre", "kilometer"], "length", 1000.0),
    (&["in", "inch", "inches", "\""], "length", 0.0254),
    (&["ft", "foot", "feet", "'"], "length", 0.3048),
    (&["yd", "yard"], "length", 0.9144),
    (&["miles", "mile", "mi"], "length", 1609.344),
    (&["mg", "milligram"], "mass", 0.001),
    (&["g", "gram"], "mass", 1.0),
    (&["kg", "kilo", "kilogram"], "mass", 1000.0),
    (&["tonnes", "tonne"], "mass", 1e6),
    (&["oz", "ounce"], "mass", 28.349523125),
    (&["lb", "pound"], "mass", 453.59237),
    (&["st", "stone"], "mass", 6350.29318),
    (&["ml", "millilitre", "milliliter"], "volume", 0.001),
    (&["l", "litre", "liter"], "volume", 1.0),
    (&["tsp", "teaspoon"], "volume", 0.005),
    (&["tbsp", "tablespoon"], "volume", 0.015),
    (&["cups", "cup"], "volume", 0.2365882365),
    (&["pints", "pint", "pt"], "volume", 0.56826125),
    (&["gallons", "gallon", "gal"], "volume", 4.54609),
    (&["us pints", "us pint"], "volume", 0.473176473),
    (&["us gallons", "us gallon"], "volume", 3.785411784),
    (&["m/s", "mps"], "speed", 1.0),
    (&["km/h", "kmh", "kph"], "speed", 1.0 / 3.6),
    (&["mph"], "speed", 0.44704),
    (&["knots", "knot", "kn"], "speed", 0.514444444),
    (&["m²", "m2", "sqm"], "area", 1.0),
    (&["ft²", "ft2", "sqft"], "area", 0.09290304),
    (&["acres", "acre"], "area", 4046.8564224),
    (&["hectares", "hectare", "ha"], "area", 10_000.0),
    (&["seconds", "second", "sec", "s"], "time", 1.0),
    (&["minutes", "minute", "min"], "time", 60.0),
    (&["hours", "hour", "h", "hr"], "time", 3600.0),
    (&["days", "day"], "time", 86_400.0),
    (&["weeks", "week"], "time", 604_800.0),
    (&["bytes", "byte", "b"], "data", 1.0),
    (&["KB", "kb"], "data", 1e3),
    (&["MB", "mb"], "data", 1e6),
    (&["GB", "gb"], "data", 1e9),
    (&["TB", "tb"], "data", 1e12),
    (&["KiB", "kib"], "data", 1024.0),
    (&["MiB", "mib"], "data", 1_048_576.0),
    (&["GiB", "gib"], "data", 1_073_741_824.0),
    // These don't start at the same zero, so they're worked out separately.
    (&["°C", "c", "celsius", "°c"], "temperature", 0.0),
    (&["°F", "f", "fahrenheit", "°f"], "temperature", 1.0),
    (&["K", "k", "kelvin"], "temperature", 2.0),
];

fn unit(name: &str) -> Option<&'static Unit> {
    let name = name.trim();
    let is_name = |unit: &&Unit| {
        unit.0.iter().any(|known| *known == name || name.strip_suffix('s').is_some_and(|one| one == *known))
    };
    UNITS.iter().find(is_name)
}

/// Such as `5 miles in km` or `72f to c`.
fn convert(text: &str) -> Option<String> {
    let (from, to) = [" to ", " as ", " in "].iter().find_map(|word| text.rsplit_once(word))?;
    let split = from.find(|c: char| !(c.is_ascii_digit() || ".,-".contains(c)))?;
    let (number, from) = from.split_at(split);
    let number: f64 = number.replace(',', "").parse().ok()?;
    let (from, to) = (unit(from)?, unit(to)?);
    if from.1 != to.1 {
        return None;
    }
    let value = if from.1 == "temperature" {
        let celsius = match from.2 {
            0.0 => number,
            1.0 => (number - 32.0) / 1.8,
            _ => number - 273.15,
        };
        match to.2 {
            0.0 => celsius,
            1.0 => celsius * 1.8 + 32.0,
            _ => celsius + 273.15,
        }
    } else {
        number * from.2 / to.2
    };
    // Nobody needs more than this many digits of a conversion.
    let digits = value.abs().max(1e-9).log10().floor() as i32;
    let scale = 10f64.powi((5 - digits).clamp(0, 12));
    Some(format!("{} {}", format((value * scale).round() / scale), to.0[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_out_sums() {
        for (text, expected) in [
            ("12*7.5", "90"),
            ("2+3*4", "14"),
            ("(2+3)*4 =", "20"),
            ("0.1+0.2", "0.3"),
            ("2^3^2", "512"),
            ("-3 - -5", "2"),
            ("1,250 x 2", "2500"),
            ("20% of 60", "12"),
            ("sqrt(144)+1", "13"),
            ("10/4", "2.5"),
            ("2*pi", "6.2831853072"),
        ] {
            assert_eq!(answer(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn converts() {
        for (text, expected) in [
            ("5 miles in km", "8.04672 km"),
            ("72f to c", "22.2222 °C"),
            ("10 in to cm", "25.4 cm"),
            ("6 ft in m", "1.8288 m"),
            ("11 stone in kg", "69.8532 kg"),
            ("2 hours in minutes", "120 minutes"),
            ("500 gb in gib", "465.661 GiB"),
        ] {
            assert_eq!(answer(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn leaves_other_text_alone() {
        for text in ["", "firefox", "7", "7-zip", "x", "c++", "5 miles in kg", "1/0", "notes (old", "2024-", "vs code in c"] {
            assert_eq!(answer(text), None, "{text}");
        }
    }
}
