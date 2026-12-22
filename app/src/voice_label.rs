//! Display-only name fix for the voice picker. The pack files (pack.json, manifest, models) are never
//! touched: this only changes the text shown in the list. A pack that already says "Layla" is unchanged,
//! and any other pack, including open-fp231, shows exactly as its own name says.
pub const NAME: &str = "Layla, open Arabic voice";
const FOLDER: &str = "voice-profile";
const TAIL: &str = ", tested languages:";

/// A legacy label on the shipped pack is replaced by the voice's own name, keeping the tested-languages
/// tail. Only that one folder is touched, so a user's own packs keep exactly the label they carry.
pub fn display_label(folder: &str, label: &str) -> String {
    if label.starts_with(NAME) { return label.to_string() }
    if folder != FOLDER { return label.to_string() }
    let rest = label.find(TAIL).map(|i| &label[i..]).unwrap_or("");
    format!("{NAME}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn legacy_label_is_mapped_and_the_rest_kept() {
        let l = "Legacy own voice (ONNX engine, no index), tested languages: Arabic";
        assert_eq!(display_label("voice-profile", l), "Layla, open Arabic voice, tested languages: Arabic");
        assert_eq!(display_label("voice-profile", "Legacy own voice"), "Layla, open Arabic voice");
        assert_eq!(display_label("anything", l), l);
    }
    #[test] fn new_and_other_packs_are_untouched() {
        for (f, l) in [("voice-profile", "Layla, open Arabic voice, tested languages: Arabic"), ("open-fp231", "Open fp231, tested languages: English"), ("x", "Off, your normal voice"), ("other", "Some other pack")] {
            assert_eq!(display_label(f, l), l.to_string())
        }
    }
}
