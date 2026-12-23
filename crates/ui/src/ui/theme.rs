//! Host-supplied DTCG 2025.10 subset. Each `color` entry is an opaque
//! sRGB token with three components in 0..=1. Each `space` entry is a number
//! of cells in 0..=2. A `$value` may alias another token of the same type,
//! e.g. `{color.ink}`. Resolve aliases after overlaying each new file.

use serde_json::Value;
use std::collections::BTreeMap;

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Palette {
    pub canvas: Rgb,
    pub ink: Rgb,
    pub muted: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
}

/// Classic is the black-and-white default. The caller chooses a preset and
/// applies overrides explicitly. Documents can only request semantic roles.
#[derive(Debug, Clone)]
pub struct Theme {
    raw: BTreeMap<String, Value>,
    pub(super) palette: Palette,
    pub(super) gap: usize,
    pub(super) pad: usize,
}

impl Default for Theme {
    fn default() -> Self {
        Self::preset("classic").expect("valid Classic preset")
    }
}

impl Theme {
    /// Supported names are `classic`, `spruce` and `cobalt`.
    pub fn preset(name: &str) -> Result<Self, String> {
        let source = match name {
            "classic" => include_str!("../../examples/themes/classic.tokens.json"),
            "spruce" => include_str!("../../examples/themes/spruce.tokens.json"),
            "cobalt" => include_str!("../../examples/themes/cobalt.tokens.json"),
            _ => return Err("Unknown theme preset".into()),
        };
        Self::load(
            BTreeMap::new(),
            &serde_json::from_str(source).map_err(|_| "Invalid preset")?,
        )
    }

    /// Apply a partial token file transactionally. An error leaves the
    /// previous theme untouched, including aliases to overridden roles.
    pub fn with_tokens(&self, json: &Value) -> Result<Self, String> {
        Self::load(self.raw.clone(), json)
    }

    fn load(mut raw: BTreeMap<String, Value>, json: &Value) -> Result<Self, String> {
        for (group, entries) in json.as_object().ok_or("Expected a token object")? {
            let ty = match group.as_str() {
                "color" => "color",
                "space" => "number",
                _ => return Err("Expected color or space group".into()),
            };
            for (key, token) in entries.as_object().ok_or("Expected a token group")? {
                let path = format!("{group}.{key}");
                if !matches!(
                    path.as_str(),
                    "color.canvas"
                        | "color.ink"
                        | "color.muted"
                        | "color.border"
                        | "color.accent"
                        | "color.onAccent"
                        | "space.gap"
                        | "space.pad"
                ) {
                    return Err(format!("Unknown token in {group}"));
                }
                if token["$type"] != ty
                    || token.get("$value").is_none()
                    || token.as_object().is_none_or(|t| t.len() != 2)
                {
                    return Err(format!("{path} requires $type {ty} and $value"));
                }
                raw.insert(path, token["$value"].clone());
            }
        }
        let resolve = |path: &str| -> Result<&Value, String> {
            let mut current = path;
            for _ in 0..raw.len() {
                let value = raw
                    .get(current)
                    .ok_or_else(|| format!("Unknown token or alias at {path}"))?;
                let Some(alias) = value.as_str() else {
                    return Ok(value);
                };
                let Some(reference) = alias.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                else {
                    return Err(format!("Expected a token alias at {path}"));
                };
                if reference.split('.').next() != path.split('.').next() {
                    return Err(format!("Incompatible alias at {path}"));
                }
                current = reference;
            }
            Err(format!("Cyclic alias at {path}"))
        };
        let space = |path: &str| {
            resolve(path)?
                .as_u64()
                .filter(|v| *v <= 2)
                .map(|n| n as usize)
                .ok_or_else(|| format!("{path} needs 0, 1 or 2 cells"))
        };
        let rgb = |path: &str| -> Result<Rgb, String> {
            let color = resolve(path)?;
            let error =
                || format!("{path} needs opaque sRGB with three components between 0 and 1");
            let components = color["components"].as_array().ok_or_else(error)?;
            if color["colorSpace"] != "srgb"
                || components.len() != 3
                || color.get("alpha").is_some_and(|a| a.as_f64() != Some(1.))
                || color.as_object().is_some_and(|o| {
                    o.keys()
                        .any(|k| !matches!(k.as_str(), "alpha" | "components" | "colorSpace"))
                })
            {
                return Err(error());
            }
            let mut rgb = [0; 3];
            for (channel, input) in rgb.iter_mut().zip(components) {
                let n = input
                    .as_f64()
                    .filter(|v| (0.0..=1.).contains(v))
                    .ok_or_else(error)?;
                *channel = (255. * n).round() as u8;
            }
            Ok(rgb)
        };
        let palette = Palette {
            canvas: rgb("color.canvas")?,
            ink: rgb("color.ink")?,
            muted: rgb("color.muted")?,
            border: rgb("color.border")?,
            accent: rgb("color.accent")?,
            on_accent: rgb("color.onAccent")?,
        };
        for (name, fg, bg, min) in [
            ("color.ink", palette.ink, palette.canvas, 4.5),
            ("color.muted", palette.muted, palette.canvas, 4.5),
            ("color.border", palette.border, palette.canvas, 3.),
            ("color.accent", palette.accent, palette.canvas, 4.5),
            ("color.onAccent", palette.on_accent, palette.accent, 4.5),
        ] {
            let (a, b) = (luminance(fg), luminance(bg));
            if (a.max(b) + 0.05) / (a.min(b) + 0.05) < min {
                return Err(format!(
                    "Increase contrast for {name} to at least {min} to one"
                ));
            }
        }
        Ok(Self {
            gap: space("space.gap")?,
            pad: space("space.pad")?,
            palette,
            raw,
        })
    }
}

fn luminance(rgb: Rgb) -> f64 {
    let [r, g, b] = rgb.map(|channel| {
        let n = f64::from(channel) / 255.;
        if n <= 0.04045 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
