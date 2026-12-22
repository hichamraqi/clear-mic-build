//! Explicit supported transport selection. No installation or default-device API.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Route { VbCable, Vac471Lite }
impl Route {
 pub fn label(self)->&'static str { match self { Self::VbCable=>"VB-Audio VB-CABLE (already installed)", Self::Vac471Lite=>"VAC 4.71 Lite - Line 1 (already installed, private home/non-income use only)" } }
 pub fn recording_label(self)->&'static str {match self {Self::VbCable=>"CABLE Output (VB-Audio Virtual Cable)",Self::Vac471Lite=>"Line 1 (Virtual Audio Cable)"}}
 pub fn accepts_hardware(self,id:&str)->bool {match self {Self::VbCable=>id.eq_ignore_ascii_case("VBAudioVACWDM"),Self::Vac471Lite=>id.eq_ignore_ascii_case("VirtualAudioCable_83ed7f0e")}}
 pub fn accepts_render_label(self,label:&str)->bool {match self {
  // VB-Audio's reference manual writes the 16-channel name as "CABLE In 16ch"; some installs list it
  // with a space, and Windows appends the driver in parentheses. It is the same virtual cable as
  // "CABLE Input" (one driver, one cable), so compare the name part with the spaces removed. The vendor
  // hardware identity is still checked at open: this only widens the accepted names of one endpoint.
  Self::VbCable=>{
   let head=label.split('(').next().unwrap_or(label);
   let norm:String=head.chars().filter(|c|!c.is_whitespace()).collect::<String>().to_ascii_lowercase();
   label=="CABLE Input"||label.starts_with("CABLE Input (")||norm=="cablein16ch"
  }
  Self::Vac471Lite=>label=="Line 1 (Virtual Audio Cable)"}}
 /// The primary name of the endpoint itself. VB-CABLE installs both "CABLE Input" and "CABLE In 16ch"
 /// (the A+B pack), so the second one is only a fallback: matching both at once made the route
 /// ambiguous and the session refused to start. The name is for display and ordering; the vendor
 /// hardware identity is still required at open.
 pub fn accepts_primary_label(self,label:&str)->bool{match self{
  Self::VbCable=>label=="CABLE Input"||label.starts_with("CABLE Input ("),
  Self::Vac471Lite=>label=="Line 1 (Virtual Audio Cable)"}}
 pub fn from_selection(index:isize)->Option<Self>{match index{0=>Some(Self::VbCable),1=>Some(Self::Vac471Lite),_=>None}}
 /// The number `settings.txt` keeps for this route. `from_selection` reads it back, so the two must agree.
 pub fn selection(self)->u8{match self{Self::VbCable=>0,Self::Vac471Lite=>1}}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn no_automatic_route(){assert_eq!(Route::from_selection(-1),None);assert_eq!(Route::from_selection(2),None);assert_eq!(Route::from_selection(0),Some(Route::VbCable));assert_eq!(Route::from_selection(1),Some(Route::Vac471Lite));}
 /// The number a route is saved under is the number that selects it again: `route=0` in settings.txt must
 /// select VB-CABLE, which is the route the app then opens.
 #[test]fn the_saved_number_is_the_number_that_selects_the_route(){
  for r in [Route::VbCable,Route::Vac471Lite]{assert_eq!(Route::from_selection(r.selection() as isize),Some(r),"route {:?} does not survive its own saved number",r);}
  assert_eq!(Route::VbCable.selection(),0,"VB-CABLE is the first route in the list, so its number is 0");
 }
 #[test]fn vac_exact_lite_hardware_only(){let r=Route::Vac471Lite;assert!(r.accepts_hardware("VirtualAudioCable_83ed7f0e"));assert!(r.accepts_hardware("VIRTUALAUDIOCABLE_83ED7F0E"));for bad in ["VBAudioVACWDM","VirtualAudioCable","VirtualAudioCable_83ed7f0f","ROOT\\ClearMicCapture",""]{assert!(!r.accepts_hardware(bad));}}
 #[test]fn vac_exact_render_label_only(){let r=Route::Vac471Lite;assert!(r.accepts_render_label("Line 1 (Virtual Audio Cable)"));for bad in ["Speakers (Realtek)","Line 1","Line 2 (Virtual Audio Cable)","Line 1 (Other Vendor)","CABLE Input",""]{assert!(!r.accepts_render_label(bad));}}
 #[test]fn vb_route_remains_separate(){let r=Route::VbCable;assert!(r.accepts_hardware("VBAudioVACWDM"));assert!(!r.accepts_hardware("VirtualAudioCable_83ed7f0e"));assert!(r.accepts_render_label("CABLE Input"));assert!(r.accepts_render_label("CABLE Input (VB-Audio Virtual Cable)"));
 // The 16-channel name is the same cable on installs that list it that way (VB-Audio docs); the
 // vendor hardware identity is still required at open.
 assert!(r.accepts_render_label("CABLE In 16ch"));assert!(r.accepts_render_label("CABLE In 16 ch"));
 assert!(r.accepts_render_label("CABLE In 16ch (VB-Audio Virtual Cable)"));assert!(r.accepts_render_label("CABLE In 16 Ch (VB-Audio Virtual Cable)"));
 assert!(!r.accepts_render_label("CABLE In 8ch"));assert!(!r.accepts_render_label("CABLE In 16"));
 assert!(!r.accepts_render_label("CABLE Output"));assert!(!r.accepts_render_label("Speakers"));}
 #[test]fn receiving_endpoint_names_are_not_render_names(){assert!(!Route::VbCable.accepts_render_label(Route::VbCable.recording_label()));assert_eq!(Route::Vac471Lite.recording_label(),"Line 1 (Virtual Audio Cable)");}

 #[test]fn the_primary_endpoint_wins_over_the_16ch_alias(){
  // The A+B pack lists both names on one machine; the primary must be preferred so the route stays unique.
  let r=Route::VbCable;
  assert!(r.accepts_primary_label("CABLE Input"));
  assert!(r.accepts_primary_label("CABLE Input (VB-Audio Virtual Cable)"));
  assert!(!r.accepts_primary_label("CABLE In 16ch"));
  assert!(!r.accepts_primary_label("CABLE In 16ch (VB-Audio Virtual Cable)"));
  assert!(r.accepts_render_label("CABLE In 16ch (VB-Audio Virtual Cable)"),"still accepted as a fallback");
  assert!(Route::Vac471Lite.accepts_primary_label("Line 1 (Virtual Audio Cable)"));
  assert!(!Route::Vac471Lite.accepts_primary_label("Line 2 (Virtual Audio Cable)"));
 }
}
