//! Display-only name fix for the voice picker. The pack files (pack.json, manifest, models) are never
//! touched: this only changes the text shown in the list. A pack that already says "Layla" is unchanged,
//! and any other pack, including open-fp231, shows exactly as its own name says.
pub const OLD_NAME: &str = "Hicham, own voice (ONNX engine, no index)";
pub const NEW_NAME: &str = "Layla, open Arabic voice";
const FOLDER: &str = "hicham-quality";
const TAIL: &str = ", tested languages:";

pub fn display_label(folder: &str, label: &str) -> String {
    let old_name = label.starts_with(OLD_NAME);
    let old_folder = folder == FOLDER && label.starts_with("Hicham");
    if !(old_name || old_folder) { return label.to_string() }
    let rest = if old_name { &label[OLD_NAME.len()..] } else { label.find(TAIL).map(|i| &label[i..]).unwrap_or("") };
    format!("{NEW_NAME}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn old_label_is_mapped_and_the_rest_kept() {
        let l = "Hicham, own voice (ONNX engine, no index), tested languages: Arabic";
        assert_eq!(display_label("hicham-quality", l), "Layla, open Arabic voice, tested languages: Arabic");
        assert_eq!(display_label("anything", l), "Layla, open Arabic voice, tested languages: Arabic");
        assert_eq!(display_label("hicham-quality", "Hicham renamed, tested languages: Arabic"), "Layla, open Arabic voice, tested languages: Arabic");
        assert_eq!(display_label("hicham-quality", "Hicham old"), "Layla, open Arabic voice");
    }
    #[test] fn new_and_other_packs_are_untouched() {
        for (f, l) in [("hicham-quality", "Layla, open Arabic voice, tested languages: Arabic"), ("open-fp231", "Open fp231, tested languages: English"), ("x", "Off, your normal voice"), ("other", "Hichamish stuff")] {
            if f == "other" { assert_eq!(display_label(f, l), l.to_string()) } else { assert_eq!(display_label(f, l), l) }
        }
    }
}
