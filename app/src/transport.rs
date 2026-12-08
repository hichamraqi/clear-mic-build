//! Explicit supported transport selection. No installation or default-device API.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Route { VbCable, Vac471Lite }
impl Route {
 pub fn label(self)->&'static str { match self { Self::VbCable=>"VB-Audio VB-CABLE (already installed)", Self::Vac471Lite=>"VAC 4.71 Lite - Line 1 (already installed, private home/non-income use only)" } }
 pub fn recording_label(self)->&'static str {match self {Self::VbCable=>"CABLE Output (VB-Audio Virtual Cable)",Self::Vac471Lite=>"Line 1 (Virtual Audio Cable)"}}
 pub fn accepts_hardware(self,id:&str)->bool {match self {Self::VbCable=>id.eq_ignore_ascii_case("VBAudioVACWDM"),Self::Vac471Lite=>id.eq_ignore_ascii_case("VirtualAudioCable_83ed7f0e")}}
 pub fn accepts_render_label(self,label:&str)->bool {match self {Self::VbCable=>label=="CABLE Input"||label.starts_with("CABLE Input ("),Self::Vac471Lite=>label=="Line 1 (Virtual Audio Cable)"}}
 pub fn from_selection(index:isize)->Option<Self>{match index{0=>Some(Self::VbCable),1=>Some(Self::Vac471Lite),_=>None}}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn no_automatic_route(){assert_eq!(Route::from_selection(-1),None);assert_eq!(Route::from_selection(2),None);assert_eq!(Route::from_selection(0),Some(Route::VbCable));assert_eq!(Route::from_selection(1),Some(Route::Vac471Lite));}
 #[test]fn vac_exact_lite_hardware_only(){let r=Route::Vac471Lite;assert!(r.accepts_hardware("VirtualAudioCable_83ed7f0e"));assert!(r.accepts_hardware("VIRTUALAUDIOCABLE_83ED7F0E"));for bad in ["VBAudioVACWDM","VirtualAudioCable","VirtualAudioCable_83ed7f0f","ROOT\\ClearMicCapture",""]{assert!(!r.accepts_hardware(bad));}}
 #[test]fn vac_exact_render_label_only(){let r=Route::Vac471Lite;assert!(r.accepts_render_label("Line 1 (Virtual Audio Cable)"));for bad in ["Speakers (Realtek)","Line 1","Line 2 (Virtual Audio Cable)","Line 1 (Other Vendor)","CABLE Input",""]{assert!(!r.accepts_render_label(bad));}}
 #[test]fn vb_route_remains_separate(){let r=Route::VbCable;assert!(r.accepts_hardware("VBAudioVACWDM"));assert!(!r.accepts_hardware("VirtualAudioCable_83ed7f0e"));assert!(r.accepts_render_label("CABLE Input"));assert!(r.accepts_render_label("CABLE Input (VB-Audio Virtual Cable)"));assert!(!r.accepts_render_label("CABLE In 16 Ch"));assert!(!r.accepts_render_label("Speakers"));}
 #[test]fn receiving_endpoint_names_are_not_render_names(){assert!(!Route::VbCable.accepts_render_label(Route::VbCable.recording_label()));assert_eq!(Route::Vac471Lite.recording_label(),"Line 1 (Virtual Audio Cable)");}
}
