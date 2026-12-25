//! The template that puts the policy's settings in Windows' Group Policy
//! editor: an ADMX file with what each one writes to the registry, and an
//! ADML file with the English text.
//!
//! Both are made from [`Setting::ALL`], so a new setting is in them without
//! anybody thinking of it. The key and the names of the values are those
//! `places/registry.rs` reads.

use std::fmt::Write as _;

use super::places::GROUP_POLICY_SUBKEY;
use super::settings::{Rule, Setting, Takes};

/// The two files, by the names Windows looks for them under in its
/// `PolicyDefinitions` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// `enodix.admx`.
    pub settings: String,
    /// `en-US\enodix.adml`.
    pub text: String,
}

impl Template {
    pub const SETTINGS_FILE: &'static str = "enodix.admx";
    pub const TEXT_FOLDER: &'static str = "en-US";
    pub const TEXT_FILE: &'static str = "enodix.adml";
}

/// Of both files' own format; the editor refuses text that is older than the
/// settings, and here they are always made together.
const REVISION: &str = "1.0";

const XML: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";
const SCHEMA: &str = "xmlns=\"http://schemas.microsoft.com/GroupPolicy/2006/07/PolicyDefinitions\"";

/// The template of this version, `version`, of the program called `product`.
pub fn template(product: &str, version: &str) -> Template {
    let mut settings = String::new();
    let mut strings = Strings::default();
    let mut presentations = String::new();
    strings.add("category", product);
    // Which version brought a setting is not known here. One that is older
    // than the template lists what it does not know as not applied.
    strings.add(
        "supported",
        &format!("{product}. This template was written by version {version}."),
    );
    for &setting in Setting::ALL {
        let key = setting.file_key();
        strings.add(key, &name(setting));
        strings.add(&format!("{key}_help"), &help(setting));
        let (shown, body) = in_the_editor(setting, &mut strings);
        let presentation = match shown.is_empty() {
            true => String::new(),
            false => {
                let _ = writeln!(
                    presentations,
                    "      <presentation id=\"{key}\">\n{shown}      </presentation>"
                );
                format!(" presentation=\"$(presentation.{key})\"")
            }
        };
        // A value written by the policy itself is named here, one of an
        // element with the element.
        let value_name = match presentation.is_empty() {
            true => format!(" valueName=\"{key}\""),
            false => String::new(),
        };
        let _ = write!(
            settings,
            "    <policy name=\"{key}\" class=\"Machine\" displayName=\"$(string.{key})\" \
             explainText=\"$(string.{key}_help)\"{presentation} \
             key=\"{GROUP_POLICY_SUBKEY}\"{value_name}>\n\
             \x20     <parentCategory ref=\"enodix\"/>\n\
             \x20     <supportedOn ref=\"supported\"/>\n\
             {body}\
             \x20   </policy>\n"
        );
    }
    Template {
        settings: format!(
            "{XML}\
             <policyDefinitions {SCHEMA} revision=\"{REVISION}\" schemaVersion=\"1.0\">\n\
             \x20 <policyNamespaces>\n\
             \x20   <target prefix=\"enodix\" namespace=\"Enodix.Policies\"/>\n\
             \x20 </policyNamespaces>\n\
             \x20 <resources minRequiredRevision=\"{REVISION}\"/>\n\
             \x20 <supportedOn>\n\
             \x20   <definitions>\n\
             \x20     <definition name=\"supported\" displayName=\"$(string.supported)\"/>\n\
             \x20   </definitions>\n\
             \x20 </supportedOn>\n\
             \x20 <categories>\n\
             \x20   <category name=\"enodix\" displayName=\"$(string.category)\"/>\n\
             \x20 </categories>\n\
             \x20 <policies>\n\
             {settings}\
             \x20 </policies>\n\
             </policyDefinitions>\n"
        ),
        text: format!(
            "{XML}\
             <policyDefinitionResources {SCHEMA} revision=\"{REVISION}\" schemaVersion=\"1.0\">\n\
             \x20 <displayName>{product}</displayName>\n\
             \x20 <description>{product}</description>\n\
             \x20 <resources>\n\
             \x20   <stringTable>\n\
             {}\
             \x20   </stringTable>\n\
             \x20   <presentationTable>\n\
             {presentations}\
             \x20   </presentationTable>\n\
             \x20 </resources>\n\
             </policyDefinitionResources>\n",
            strings.0,
            product = escaped(product),
        ),
    }
}

/// The text table.
#[derive(Default)]
struct Strings(String);

impl Strings {
    fn add(&mut self, id: &str, text: &str) {
        let _ = writeln!(
            self.0,
            "      <string id=\"{id}\">{}</string>",
            escaped(text)
        );
    }
}

/// What the list in the editor shows. "Enabled" says what it does only
/// where there is one thing to enable.
fn name(setting: Setting) -> String {
    match (setting.takes(), &setting.rules()[..]) {
        (Takes::Word, [only]) => format!("{}: {}", setting.title(), only.word()),
        _ => setting.title().into(),
    }
}

/// The help beside a setting that is open.
fn help(setting: Setting) -> String {
    let rules = setting.rules();
    let mut help = match &rules[..] {
        [only] => setting.explanation(only).to_owned(),
        several => several
            .iter()
            .map(|rule| format!("{}: {}", capital(rule.word()), setting.explanation(rule)))
            .collect::<Vec<_>>()
            .join("\n\n"),
    };
    let write = match setting.takes() {
        Takes::Word => None,
        Takes::Minutes { .. } => Some(format!("Write {}.", setting.on_windows())),
        Takes::Server => Some(format!(
            "Write {}. The port can be left out.",
            setting.on_windows()
        )),
        Takes::Folder => Some(format!(
            "Write {}. Variables such as %USERPROFILE% are not known.",
            setting.on_windows()
        )),
        Takes::Folders => Some(format!(
            "Write one folder on each line, each as {}. Variables such as %USERPROFILE% are \
             not known.",
            setting.on_windows()
        )),
    };
    for paragraph in write.into_iter().chain([
        "Disabled, or not configured: Group Policy leaves this to the user. A policy file on the \
         computer can still decide it."
            .to_owned(),
        format!(
            "In a policy file, this setting is called {}.",
            setting.file_key()
        ),
    ]) {
        help.push_str("\n\n");
        help.push_str(&paragraph);
    }
    help
}

/// What the editor asks for in `setting` (nothing where "Enabled" says it
/// all), and what it writes.
fn in_the_editor(setting: Setting, strings: &mut Strings) -> (String, String) {
    let key = setting.file_key();
    let element =
        |element: String| format!("      <elements>\n        {element}\n      </elements>\n");
    let id = format!("id=\"{key}\" valueName=\"{key}\" required=\"true\"");
    match (setting.takes(), &setting.rules()[..]) {
        (Takes::Word, [only]) => (
            String::new(),
            format!(
                "      <enabledValue><string>{}</string></enabledValue>\n\
                 \x20     <disabledValue><string>{}</string></disabledValue>\n",
                only.word(),
                super::settings::ALLOWED,
            ),
        ),
        (Takes::Word, several) => {
            let mut items = String::new();
            for rule in several {
                let word = rule.word();
                strings.add(&format!("{key}_{word}"), &capital(word));
                let _ = write!(
                    items,
                    "\n          <item displayName=\"$(string.{key}_{word})\">\
                     <value><string>{word}</string></value></item>"
                );
            }
            (
                format!(
                    "        <dropdownList refId=\"{key}\" noSort=\"true\">Rule</dropdownList>\n"
                ),
                element(format!("<enum {id}>{items}\n        </enum>")),
            )
        }
        (Takes::Folder | Takes::Server, _) => (
            format!(
                "        <textBox refId=\"{key}\"><label>{}</label></textBox>\n",
                escaped(setting.title())
            ),
            element(format!("<text {id}/>")),
        ),
        (Takes::Minutes { most }, rules) => {
            let such_as = rules.first().and_then(Rule::value).unwrap_or("1");
            (
                format!(
                    "        <decimalTextBox refId=\"{key}\" defaultValue=\"{such_as}\">\
                     Minutes</decimalTextBox>\n"
                ),
                element(format!(
                    "<decimal {id} minValue=\"1\" maxValue=\"{most}\"/>"
                )),
            )
        }
        (Takes::Folders, _) => (
            format!(
                "        <text>One folder on each line</text>\n\
                 \x20       <multiTextBox refId=\"{key}\"/>\n"
            ),
            element(format!("<multiText {id}/>")),
        ),
    }
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// `text` for the inside of an element.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
