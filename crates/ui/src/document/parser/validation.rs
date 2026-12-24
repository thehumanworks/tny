use super::*;

fn identifier(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Parser<'_> {
    pub(super) fn validate(&mut self, at: usize, node: &Node) -> Result<(), Diagnostic> {
        use Kind::*;
        let kind = node.kind;
        let field = matches!(kind, Input | Check | Slider | Choice)
            || (kind == Series && node.attr("id").is_some());
        let in_form = self.parents.contains(&Form);

        if (kind == Option) != (self.parents.last() == Some(&Choice)) {
            return Err(self.error(
                at,
                "T114",
                "Put <option> directly inside <choice> and only there.",
            ));
        }
        if self.parents.contains(&When) && (field || matches!(kind, Form | Button | When)) {
            return Err(self.error(at, "T114", "Use only display content inside <when>."));
        }
        if !in_form && (field || matches!(kind, Output | When)) {
            return Err(self.error(at, "T114", "Place fields and bindings inside a form."));
        }
        if kind == Form && self.form_id.is_some() {
            return Err(self.error(at, "T114", "Use at most one form in a document."));
        }

        let required = |name: &str| {
            node.attr(name)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| self.error(at, "T102", format!("Add a nonempty {name} attribute.")))
        };
        if matches!(kind, Input | Choice | Slider | Progress | Series) {
            required("label")?;
        }
        if kind == Series {
            if required("unit")?.len() > 32 {
                return Err(self.error(at, "T120", "Keep units within 32 bytes."));
            }
            if let Some(name) = node.attr("ref") {
                if !identifier(name)
                    || node.attr("mode") == Some("bars")
                    || node.attr("values").is_some()
                    || node.attr("ids").is_some()
                {
                    return Err(self.error(
                        at,
                        "T105",
                        "Use a short host reference on a trend without inline data.",
                    ));
                }
            } else {
                crate::chart::Series::inline(node)
                    .map_err(|message| self.error(at, "T107", message))?;
            }
        }
        if kind == Image {
            required("alt")?;
            if !identifier(required("ref")?) {
                return Err(self.error(at, "T105", "Use a short asset ID supplied by the host."));
            }
        }
        if kind == Option {
            required("value")?;
        }
        for name in ["label", "alt", "title"] {
            if node.attr(name).is_some_and(|s| s.len() > MAX_LABEL) {
                return Err(self.error(at, "T120", format!("Keep {name} within 512 UTF-8 bytes.")));
            }
        }
        if matches!(kind, Input | Option | Choice)
            && node.attr("value").is_some_and(|s| s.len() > MAX_ANSWER)
        {
            return Err(self.error(at, "T120", "Keep this value within 1024 UTF-8 bytes."));
        }
        for (name, allowed) in [
            ("gap", &["0", "1", "2"][..]),
            ("mode", &["trend", "bars"]),
            ("tone", &["normal", "muted", "accent"]),
            ("weight", &["normal", "bold"]),
            ("variant", &["primary", "secondary"]),
            ("action", &["submit", "reset", "cancel"]),
        ] {
            if node.attr(name).is_some_and(|s| !allowed.contains(&s)) {
                return Err(self.error(
                    at,
                    if name == "gap" { "T107" } else { "T108" },
                    format!(
                        "Use one of these values for {name} — {}.",
                        allowed.join(", ")
                    ),
                ));
            }
        }

        let integer = |name: &str| {
            let s = required(name)?;
            s.parse::<i32>()
                .ok()
                .filter(|_| !s.starts_with('+'))
                .ok_or_else(|| {
                    self.error(
                        at,
                        "T107",
                        format!("Write {name} as a signed 32-bit integer."),
                    )
                })
        };
        if kind == Progress && !valid_progress(f64::from(integer("value")?)) {
            return Err(self.error(at, "T107", "Keep progress between 0 and 100."));
        }
        if kind == Slider {
            let (min, max, value) = (integer("min")?, integer("max")?, integer("value")?);
            if min >= max || !(min..=max).contains(&value) {
                return Err(self.error(
                    at,
                    "T107",
                    "Make min less than max and keep value within that range.",
                ));
            }
        }

        let id = if kind == Button {
            let action = required("action")?;
            Some(node.attr("id").unwrap_or(action))
        } else if field || kind == Form {
            Some(required("id")?)
        } else {
            None
        };
        let binding = if matches!(kind, Output | When) {
            Some(required("for")?)
        } else {
            None
        };
        if id.or(binding).is_some_and(|s| !identifier(s)) {
            return Err(self.error(at, "T103", "Start the ID with an ASCII letter. Use up to 48 letters, digits, underscores or hyphens."));
        }

        if let Some(id) = id {
            if !self.ids.insert(id.into()) {
                return Err(self.error(
                    at,
                    "T104",
                    "Choose a unique ID. A button without an ID uses its action.",
                ));
            }
            if field {
                self.fields.insert(id.into(), kind);
            } else if kind == Form {
                self.form_id = Some(id.into());
            } else if !in_form {
                self.standalone.get_or_insert(at);
            }
        }
        if let Some(name) = binding {
            self.bindings.push((at, kind, name.into()));
        }
        Ok(())
    }

    /// Resolve bindings after collecting every field, allowing forward references.
    pub(super) fn finish(&self) -> Result<(), Diagnostic> {
        if let Some(at) = self.standalone
            && self.form_id.is_some()
        {
            return Err(self.error(at, "T114", "Move this button inside the form it controls."));
        }
        for (at, kind, name) in &self.bindings {
            let Some(field) = self.fields.get(name) else {
                return Err(self.error(*at, "T115", "Set for to a field ID in this form."));
            };
            if *kind == Kind::When && *field != Kind::Check {
                return Err(self.error(*at, "T115", "Bind <when> to a checkbox in this form."));
            }
        }
        Ok(())
    }
}
