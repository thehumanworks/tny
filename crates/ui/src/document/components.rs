use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Content {
    Container,
    Label,
    Leaf,
}

#[derive(Serialize)]
pub(super) struct Component {
    #[serde(skip)]
    pub tag: Kind,
    group: &'static str,
    pub kind: Content,
    pub attributes: &'static [&'static str],
    summary: &'static str,
    example: &'static str,
}

// Generate the closed set of component kinds and their authoring vocabulary
// together. Markdown is a syntax node and has no component tag.
macro_rules! components {
    ($($tag:ident $name:literal $group:literal $kind:ident [$($attr:literal),*] $help:literal $example:literal;)*) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Kind {
            Markdown,
            $($tag,)*
        }

        impl Kind {
            pub const fn as_str(self) -> &'static str {
                match self {
                    Self::Markdown => "markdown",
                    $(Self::$tag => $name,)*
                }
            }
        }

        pub(super) const COMPONENTS: &[Component] = &[
            $(Component {
                tag: Kind::$tag,
                group: $group,
                kind: Content::$kind,
                attributes: &[$($attr),*],
                summary: $help,
                example: concat!($example, ".tny.md"),
            },)*
        ];
    };
}

components! {
    Stack "stack" "Layout" Container ["gap"] "Stack children vertically." "build";
    Row "row" "Layout" Container ["gap"] "Place children side by side when space permits." "cover";
    Box "box" "Layout" Container ["title"] "Group content inside a border." "build";
    Divider "divider" "Layout" Leaf [] "Separate two regions with a rule." "build";
    Text "text" "Display" Label ["tone", "weight"] "Emphasize text using a theme role." "build";
    Image "image" "Display" Leaf ["ref", "alt"] "Show a host-supplied image or its description." "cover";
    Progress "progress" "Display" Leaf ["label", "value"] "Show a percentage from 0 to 100." "build";
    Series "series" "Display" Leaf ["label", "unit", "values", "ids", "mode", "id", "ref"] "Plot a trend or signed bars. Add id inside a form to select a sample." "series";
    Output "output" "Display" Leaf ["for"] "Mirror a field in the same form." "build";
    Input "input" "Fields" Leaf ["id", "label", "value", "required"] "Edit one line of text." "cover";
    Check "check" "Fields" Label ["id", "checked"] "Toggle a boolean value." "cover";
    Choice "choice" "Fields" Container ["id", "label", "value"] "Select a single option." "print";
    Option "option" "Fields" Label ["value"] "Give a choice value a readable label." "print";
    Slider "slider" "Fields" Leaf ["id", "label", "min", "max", "value"] "Adjust a bounded integer." "print";
    Form "form" "Behaviour" Container ["id"] "Collect and validate named values together." "cover";
    When "when" "Behaviour" Container ["for"] "Show content when a checkbox is checked." "print";
    Button "button" "Behaviour" Label ["id", "action", "variant"] "Submit, cancel or reset the form." "submit";
}

/// The component vocabulary used by the compiler and editor tools.
pub fn registry() -> Value {
    Value::Object(
        COMPONENTS
            .iter()
            .map(|component| {
                (
                    component.tag.as_str().to_owned(),
                    serde_json::json!(component),
                )
            })
            .collect(),
    )
}
