# Clear Mic: user guide

Clear Mic cleans your headset microphone live (removes hum and noise) and sends the result to a virtual audio cable. Your call app (for example Telegram) uses that cable as its microphone. Optional: mix music from a second cable, change the pitch of your voice while you talk, and hear your own processed voice in headphones. Personal use, not certified.

## What you need first
- Windows 11 (Windows 10 probably works, untested). No admin rights.
- A virtual cable already installed: VB-CABLE (free) or VAC 4.71 Lite (free for private home use only). Clear Mic never installs drivers or changes Windows default devices.
- Headphones.

## Main window, in Tab order
Microphone input, Virtual route, Gain boost box (Increase, Lower, Zero; 1 dB steps), Start, Stop, Refresh devices, Delete logs, Status box, Export diagnostics, Start with Windows, Music on/off, Music cable, Headphone monitor, Call music level, Headphone music level, Ducking, Noise reduction, Change my voice pitch, Self-monitor on/off, Self-monitor headphones, Self-monitor volume (Lower, Increase), Check for updates, Install update, Not now, Restore previous version.

## Use
1. Run clear-mic.exe. A second launch just brings the first window forward (focus goes to Stop if running, Start if stopped).
2. Choose your Microphone input and the Virtual route (your cable) with Tab and the arrow keys.
3. Press Start (Space or Enter). NVDA should say "Started" and you hear a short beep in your headphones. If you hear nothing, the speech helper file (nvdaControllerClient64.dll, from the NVDA project, LGPL-2.1) may be missing next to clear-mic.exe; the app notes this in the Status box at startup, and the Status box always shows everything. Beeps are never sent to your call.
4. In your call app pick the cable as microphone.
5. Press Stop when done.
Tab, Shift+Tab move; arrows change lists; Space/Enter press buttons; Esc closes the pitch page.

## Noise reduction
On by default. It removes steady hum and hiss before the voice reaches the call. Turn it off to send the microphone exactly as it is. The box is locked while a session runs; the new setting applies on the next Start.

## Bypass the filter
One checkbox: "Bypass the filter: my voice goes to the cable unfiltered, with the app's level matching and limiter still in the path". While it is ticked, the call hears your voice with no noise reduction and no pitch, and the app's own level matching and limiter still run: quiet speech is still lifted by +3 dB and peaks are still held at the 0.89 ceiling. It works while a session is running, without Stop and without the microphone closing, and unticking it brings the filter back the same way. Both directions are a 12 ms fade, so neither way round clicks mid-word, and the voice arrives with the same delay as the filtered voice, so the call's timing does not jump. It is not a quality setting, and the self-monitor plays the same unfiltered voice. It is not remembered: every launch starts with it off.

## Self-monitor: hear your own processed voice
Off by default. It can be switched on and off while the microphone is running, and turning it off never stops the microphone.
1. Tick "Self-monitor: hear my processed voice in headphones".
2. Choose your headphones in the self-monitor device list. The app refuses a virtual cable and refuses the route the call is using, so the monitor can never feed back into the call.
3. Set the volume with Lower and Increase.

You hear exactly what the call hears, a few milliseconds late, on that device only. The monitor never goes back into the microphone, the cable or the call.
Use headphones. With speakers the microphone can pick the monitor up again and the call hears your voice twice.
The device is chosen at Start. Changing it during a session applies on the next Start and the status says so. If the monitor device is busy or unplugged, only the monitor goes quiet: your voice keeps going to the call, and the status says the monitor is not running.

## Change the pitch of your voice
Open with the "Change my voice pitch" button. The page has one control that changes the sound: "Change my voice (off = your normal voice)", plus the pitch in semitones, -4 to +4 (lower is deeper). "Reset to no change" puts it back, Esc closes the page, and the choice is kept without a separate Apply step. It applies on the next Start, and while a session is running it takes effect within a fraction of a second, with no Stop and Start.
The range stops at -4 and +4 on purpose: in Arabic tests the words stayed readable at both ends, and outside it they did not.
Moving off Off while you are talking does not interrupt you: the changer is already running behind the scenes, so the change is a short 12 millisecond blend from your normal voice into the shifted one. There is no gap and nothing to wait for, on the first move or any later one.
Off, and a pitch of 0 with the switch off, are bit-identical to your normal voice: the sound is exactly the microphone.
Not yet verified on real Windows with NVDA. The pitch is measured in the app's own tests, not heard by a person yet.

## Music needs a second, separate cable
Voice goes to one cable (for example VB-CABLE). Music needs a SECOND cable from a different product: VB-Audio HiFi Cable (free, donationware) or VB-Audio Cable A+B (paid). VB-CABLE's "CABLE In 16ch" is the same cable as "CABLE Input", not a second one, and both cannot be used at once. The app refuses that pair and the same device twice, and NVDA reads the reason. With only one cable, leave Music off. Never make either cable the Windows default playback or recording device: the player's output is set to the music cable inside the player or in Windows app volume settings, the call app's microphone is the voice cable only.

## Music with Voicemeeter (second independent cable)
If Voicemeeter (Banana or Potato) is installed, its AUX virtual input can be the music cable. Source: the official Voicemeeter manuals at vb-audio.com: playback devices are Voicemeeter virtual inputs; the matching recording devices are fed by buses B1, B2, B3. "Voicemeeter AUX Input" is bus B2, "Voicemeeter VAIO3 Input" is bus B3 (Potato). The app accepts only these two as the music cable, and captures "Voicemeeter Out B2" (older name "Voicemeeter Aux Output") or "Voicemeeter Out B3". The plain "Voicemeeter Input" (B1) is refused because it is the usual Windows sound device.
Steps: 1) In your media player choose "Voicemeeter AUX Input" as its output. 2) In Voicemeeter, find the strip that is the AUX input and turn on its B2 button (not B1). Press A1 on that strip too if you want to hear the music yourself in your headphones through Voicemeeter. 3) In Clear Mic, Music on, Music cable = "Voicemeeter AUX Input". 4) Keep the call app microphone on the voice cable only. Never make a Voicemeeter device or a cable the Windows default. Voicemeeter devices are refused as the headphone monitor. Not verified on real Windows.

## Music
Turn on Music, pick the Music cable and Headphone monitor, set the two levels. Ducking lowers music when you speak.

## Safety
If the computer is overloaded or backlog builds, Clear Mic stops the session. It never passes your raw microphone through. You hear a spoken stop message and a beep in your headphones. Check the Status box and press Start again. Close heavy programs: your laptop has 8 GB RAM.

## Problems
| Situation | Do this |
|---|---|
| Microphone or cable missing | Press Refresh devices, pick again. Check the cable is installed. |
| Echo | Use headphones. |
| Stopped by itself | Read the Status box, close heavy programs, Start again. |
| Self-monitor is silent | Check its device is your headphones and not a cable, and that nothing else is using it. Your voice still reaches the call. |
| Need to report a problem | Press Export diagnostics. It saves a bundle on your PC. Nothing is sent. No audio is stored. |
| Clean up | Delete logs removes saved logs. |
