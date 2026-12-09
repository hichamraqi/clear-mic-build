// Resolve WinMM capture index/handle through the OS device interface and devnode.
// Never infer identity or own-device exclusion from a truncated friendly name.
use std::{mem::{size_of,zeroed},ptr::*};
use windows_sys::Win32::{Foundation::*,Devices::DeviceAndDriverInstallation::*,Media::{Audio::*,Multimedia::*},Security::*,System::Threading::*};
struct Set(HDEVINFO);impl Drop for Set{fn drop(&mut self){unsafe{SetupDiDestroyDeviceInfoList(self.0);}}}
#[derive(Clone,PartialEq,Eq)]pub struct Identity{pub interface:String,pub instance:String,pub own:bool,pub cable:bool,pub vac_lite:bool}
unsafe fn wave_identity(id:u32, output:bool)->Option<Identity>{
 // System-intercepted DRV_QUERYDEVICEINTERFACE messages take an index, never an opened handle.
 let message = |msg,a,b| if output { waveOutMessage(id as usize as HWAVEOUT,msg,a,b) } else { waveInMessage(id as usize as HWAVEIN,msg,a,b) };
 let mut bytes=0u32;
 if message(DRV_QUERYDEVICEINTERFACESIZE,&mut bytes as *mut _ as usize,0)!=0||bytes<4||bytes>65536||bytes%2!=0{return None}
 let mut name=vec![0u16;bytes as usize/2];
 if message(DRV_QUERYDEVICEINTERFACE,name.as_mut_ptr() as usize,bytes as usize)!=0{return None}
 let end=name.iter().position(|&x|x==0)?;if end==0{return None}
 let set=Set(SetupDiCreateDeviceInfoList(null(),null_mut()));if set.0==INVALID_HANDLE_VALUE as isize{return None}
 let mut interface:SP_DEVICE_INTERFACE_DATA=zeroed();interface.cbSize=size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
 if SetupDiOpenDeviceInterfaceW(set.0,name.as_ptr(),0,&mut interface)==0{return None}
 let mut device:SP_DEVINFO_DATA=zeroed();device.cbSize=size_of::<SP_DEVINFO_DATA>() as u32;
 // Official API fills DevInfo even when the optional detail buffer is omitted.
 let result=SetupDiGetDeviceInterfaceDetailW(set.0,&interface,null_mut(),0,null_mut(),&mut device);
 if result==0&&GetLastError()!=ERROR_INSUFFICIENT_BUFFER{return None}
 let mut id=[0u16;512];if SetupDiGetDeviceInstanceIdW(set.0,&device,id.as_mut_ptr(),id.len() as u32,null_mut())==0{return None}
 let n=id.iter().position(|&x|x==0)?;
 let mut ids=[0u16;2048];let mut property_type=0;let mut required=0;
 if SetupDiGetDeviceRegistryPropertyW(set.0,&device,SPDRP_HARDWAREID,&mut property_type,ids.as_mut_ptr() as *mut u8,(ids.len()*2) as u32,&mut required)==0||property_type!=7||required<4||required as usize>ids.len()*2||required%2!=0{return None}
 let ids=&ids[..required as usize/2];if ids[ids.len()-1]!=0||ids[ids.len()-2]!=0{return None}
 let own=ids.split(|&x|x==0).filter(|v|!v.is_empty()).any(|v|String::from_utf16_lossy(v).eq_ignore_ascii_case(r"ROOT\ClearMicCapture"));
 let cable=ids.split(|&x|x==0).filter(|v|!v.is_empty()).any(|v|String::from_utf16_lossy(v).eq_ignore_ascii_case("VBAudioVACWDM"));
 let vac_lite=ids.split(|&x|x==0).filter(|v|!v.is_empty()).any(|v|clear_mic::transport::Route::Vac471Lite.accepts_hardware(&String::from_utf16_lossy(v)));
 Some(Identity{cable,vac_lite,interface:String::from_utf16_lossy(&name[..end]),instance:String::from_utf16_lossy(&id[..n]),own})
}
pub unsafe fn index(id:u32)->Option<Identity>{wave_identity(id,false)}
pub unsafe fn opened(handle:HWAVEIN)->Result<Identity,clear_mic::opened_identity::ResolveError>{
 let mut id=u32::MAX;let result=waveInGetID(handle,&mut id);
 clear_mic::opened_identity::resolve(result,id,waveInGetNumDevs(),|index|wave_identity(index,false))
}
pub unsafe fn is_elevated()->Result<bool,()> {let mut token=null_mut();if OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut token)==0{return Err(())}let mut elevation:TOKEN_ELEVATION=zeroed();let mut bytes=0;let ok=GetTokenInformation(token,TokenElevation,&mut elevation as *mut _ as *mut _,size_of::<TOKEN_ELEVATION>() as u32,&mut bytes);CloseHandle(token);if ok==0||bytes!=size_of::<TOKEN_ELEVATION>() as u32{return Err(())}Ok(elevation.TokenIsElevated!=0)}

pub unsafe fn output_index(id:u32)->Option<Identity>{wave_identity(id,true)}
pub unsafe fn output_opened(handle:HWAVEOUT)->Result<Identity,clear_mic::opened_identity::ResolveError>{
 let mut id=u32::MAX;let result=waveOutGetID(handle,&mut id);
 clear_mic::opened_identity::resolve(result,id,waveOutGetNumDevs(),|index|wave_identity(index,true))
}
