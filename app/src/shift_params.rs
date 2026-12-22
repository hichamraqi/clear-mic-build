//! Settings for the pitch and formant voice changer (Light and Full). Pure logic: the page stores these three
//! numbers, Start converts them to the two ratios the shifter wants. Off is the default and means the normal voice.
/// Caps from the evidence: formant moves beyond 10 percent damaged Arabic words badly (CER 0.38 at 5 percent vs 0.10 unshifted,
/// engine agent), and real speech clicked at pitch +12 (5.6x) with peaks of 1.25. Pitch stays within 8 semitones.
/// The formant control is off for now: on the real stage it measured as a near no-op (envelope factor
/// 0.95-1.0, failing a 3 percent tolerance at every setting) while costing Arabic accuracy, so the page
/// has no formant list and the stored value stays neutral. The DSP formant code is still in dsp_voice.
pub const PITCH_MIN: i32 = -4;
pub const PITCH_MAX: i32 = 4;
pub const FORMANT_MIN: i32 = 0;
pub const FORMANT_MAX: i32 = 0;
pub const FORMANT_STEP: i32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ShiftUi { pub on: bool, pub pitch_semitones: i32, pub formant_pct: i32 }

pub fn clamp_pitch(v: i32) -> i32 { v.clamp(PITCH_MIN, PITCH_MAX) }
/// Formant moves in steps of 5 percent; any stored value is snapped into the range and onto the step.
/// Always neutral while FORMANT_MIN == FORMANT_MAX == 0: the page offers no formant list until the stage is verified.
pub fn clamp_formant(v: i32) -> i32 { (v.clamp(FORMANT_MIN, FORMANT_MAX) as f32 / FORMANT_STEP as f32).round() as i32 * FORMANT_STEP }

impl ShiftUi {
    pub fn new(on: bool, pitch_semitones: i32, formant_pct: i32) -> Self { ShiftUi { on, pitch_semitones: clamp_pitch(pitch_semitones), formant_pct: clamp_formant(formant_pct) } }
    /// True when the shifter must run: switched on and at least one knob away from neutral.
    pub fn active(&self) -> bool { self.on && (self.pitch_semitones != 0 || self.formant_pct != 0) }
    /// (pitch_ratio, formant_ratio) for the shifter. 1.0 and 1.0 are neutral.
    pub fn ratios(&self) -> (f32, f32) {
        (2f32.powf(clamp_pitch(self.pitch_semitones) as f32 / 12.0), 1.0 + clamp_formant(self.formant_pct) as f32 / 100.0)
    }
}

fn signed(v: i32, unit_one: &str, unit_many: &str, zero: &str) -> String {
    match v { 0 => zero.to_string(), 1 => format!("plus 1 {unit_one}"), -1 => format!("minus 1 {unit_one}"), v if v > 0 => format!("plus {v} {unit_many}"), v => format!("minus {} {unit_many}", -v) }
}
/// Text spoken and shown for the sliders, English first, then Arabic.
pub fn pitch_text(st: i32) -> String {
    let ar = match st { 0 => "بدون تغيير".to_string(), v if v > 0 => format!("زائد {v} نصف نغمة"), v => format!("ناقص {} نصف نغمة", -v) };
    format!("Pitch: {}. درجة الصوت: {ar}", signed(st, "semitone", "semitones", "no change"))
}
pub fn formant_text(pct: i32) -> String {
    let ar = match pct { 0 => "بدون تغيير".to_string(), v if v > 0 => format!("زائد {v} بالمئة"), v => format!("ناقص {} بالمئة", -v) };
    format!("Formant: {}. نبرة الصوت: {ar}", signed(pct, "percent", "percent", "no change"))
}
/// Spoken status pieces with signs and units, for a screen reader: "pitch plus 3 semitones", "formant minus 5 percent".
pub fn pitch_status(st: i32) -> String { format!("pitch {}", signed(st, "semitone", "semitones", "no change")) }
pub fn formant_status(pct: i32) -> String { format!("formant {}", signed(pct, "percent", "percent", "no change")) }
/// Combo list indexes are 0-based: pitch 0..=24, formant 0..=12 (the same mapping a slider would use).
pub fn pitch_to_pos(st: i32) -> i32 { clamp_pitch(st) - PITCH_MIN }
pub fn pos_to_pitch(pos: i32) -> i32 { clamp_pitch(pos + PITCH_MIN) }
pub fn formant_to_pos(pct: i32) -> i32 { (clamp_formant(pct) - FORMANT_MIN) / FORMANT_STEP }
pub fn pos_to_formant(pos: i32) -> i32 { clamp_formant(pos * FORMANT_STEP + FORMANT_MIN) }
/// Text of one list entry. NVDA reads the selected entry, so it carries sign and unit.
pub fn pitch_item_text(st: i32) -> String { match clamp_pitch(st) { 0 => "0, no change".to_string(), v if v > 0 => format!("+{v} semitones"), v => format!("{v} semitones") } }
pub fn formant_item_text(pct: i32) -> String { match clamp_formant(pct) { 0 => "0, no change".to_string(), v if v > 0 => format!("+{v} percent"), v => format!("{v} percent") } }
pub const PITCH_SLIDER_MAX: i32 = PITCH_MAX - PITCH_MIN;
pub const FORMANT_SLIDER_MAX: i32 = (FORMANT_MAX - FORMANT_MIN) / FORMANT_STEP;

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn default_is_off_and_neutral() {
        let d = ShiftUi::default(); assert!(!d.on && !d.active()); assert_eq!(d.ratios(), (1.0, 1.0));
        assert!(!ShiftUi::new(true, 0, 0).active()); assert!(ShiftUi::new(true, 1, 0).active()); assert!(!ShiftUi::new(false, 5, 5).active());
    }
    #[test] fn ratios_follow_semitones_and_percent() {
        let (p, f) = ShiftUi::new(true, 4, 10).ratios(); assert!((p - 1.2599).abs() < 1e-3 && (f - 1.0).abs() < 1e-6);
        let (p, f) = ShiftUi::new(true, -4, -10).ratios(); assert!((p - 0.7937).abs() < 1e-3 && (f - 1.0).abs() < 1e-6);
        let (p, _) = ShiftUi::new(true, -3, 0).ratios(); assert!((p - 0.8409).abs() < 1e-3);
    }
    #[test] fn out_of_range_is_clamped_and_snapped() {
        assert_eq!(clamp_pitch(99), 4); assert_eq!(clamp_pitch(-99), -4);
        assert_eq!(clamp_formant(99), 0); assert_eq!(clamp_formant(-99), 0); assert_eq!(clamp_formant(7), 0);
        let (p, f) = ShiftUi { on: true, pitch_semitones: 500, formant_pct: -500 }.ratios(); assert!((p - 1.2599).abs() < 1e-3 && (f - 1.0).abs() < 1e-6);
    }
    #[test] fn slider_positions_round_trip() {
        for st in PITCH_MIN..=PITCH_MAX { assert_eq!(pos_to_pitch(pitch_to_pos(st)), st); }
        for pos in 0..=FORMANT_SLIDER_MAX { assert_eq!(formant_to_pos(pos_to_formant(pos)), pos); }
        assert_eq!((pitch_to_pos(0), PITCH_SLIDER_MAX, formant_to_pos(0), FORMANT_SLIDER_MAX), (4, 8, 0, 0));
        assert_eq!((pos_to_pitch(-5), pos_to_pitch(99), pos_to_formant(-5), pos_to_formant(99)), (-4, 4, 0, 0));
    }
    #[test] fn list_entries_cover_the_range_in_order() {
        let items: Vec<String> = (0..=PITCH_SLIDER_MAX).map(|i| pitch_item_text(pos_to_pitch(i))).collect();
        assert_eq!((items.len(), items[0].as_str(), items[4].as_str(), items[8].as_str()), (9, "-4 semitones", "0, no change", "+4 semitones"));
        let f: Vec<String> = (0..=FORMANT_SLIDER_MAX).map(|i| formant_item_text(pos_to_formant(i))).collect();
        assert_eq!((f.len(), f[0].as_str()), (1, "0, no change"));
    }
    #[test] fn spoken_text_has_sign_unit_and_arabic() {
        assert_eq!(pitch_text(3), "Pitch: plus 3 semitones. درجة الصوت: زائد 3 نصف نغمة");
        assert!(pitch_text(-1).starts_with("Pitch: minus 1 semitone.")); assert!(pitch_text(0).contains("no change"));
        assert_eq!(formant_text(-10), "Formant: minus 10 percent. نبرة الصوت: ناقص 10 بالمئة"); // text helper still covers the future control
    }
    #[test] fn status_pieces_have_sign_and_unit() {
        assert_eq!(pitch_status(3), "pitch plus 3 semitones"); assert_eq!(formant_status(-5), "formant minus 5 percent");
        assert_eq!(pitch_status(0), "pitch no change"); assert_eq!(pitch_status(-1), "pitch minus 1 semitone");
    }
}
