# Clear Mic: user guide

Clear Mic cleans your headset microphone live (removes hum and noise) and sends the result to a virtual audio cable. Your call app (for example Telegram) uses that cable as its microphone. Optional: mix music from a second cable. A voice changer is planned, off by default, and its engine is not built yet. Personal use, not certified.

## What you need first
- Windows 11 (Windows 10 probably works, untested). No admin rights.
- A virtual cable already installed: VB-CABLE (free) or VAC 4.71 Lite (free for private home use only). Clear Mic never installs drivers or changes Windows default devices.
- Headphones.

## Main window, in Tab order
Microphone input, Virtual route, Gain boost box (Increase, Lower, Zero; 1 dB steps), Start, Stop, Refresh devices, Delete logs, Status box, Export diagnostics, Start with Windows, Music on/off, Music cable, Headphone monitor, Call music level, Headphone music level, Ducking, Voice changer.

## Use
1. Run clear-mic.exe. A second launch just brings the first window forward (focus goes to Stop if running, Start if stopped).
2. Choose your Microphone input and the Virtual route (your cable) with Tab and the arrow keys.
3. Press Start (Space or Enter). NVDA should say "Started" and you hear a short beep in your headphones. If you hear nothing, the speech helper file (nvdaControllerClient64.dll, from the NVDA project, LGPL-2.1) may be missing next to clear-mic.exe; the app notes this in the Status box at startup, and the Status box always shows everything. Beeps are never sent to your call.
4. In your call app pick the cable as microphone.
5. Press Stop when done.
Tab, Shift+Tab move; arrows change lists; Space/Enter press buttons; Esc closes the Voice changer page.

## Music needs a second, separate cable
Voice goes to one cable (for example VB-CABLE). Music needs a SECOND cable from a different product: VB-Audio HiFi Cable (free, donationware) or VB-Audio Cable A+B (paid). VB-CABLE's "CABLE In 16ch" is the same cable as "CABLE Input", not a second one, and both cannot be used at once. The app refuses that pair and the same device twice, and NVDA reads the reason. With only one cable, leave Music off. Never make either cable the Windows default playback or recording device: the player's output is set to the music cable inside the player or in Windows app volume settings, the call app's microphone is the voice cable only.

## Music with Voicemeeter (second independent cable)
If Voicemeeter (Banana or Potato) is installed, its AUX virtual input can be the music cable. Source: the official Voicemeeter manuals at vb-audio.com: playback devices are Voicemeeter virtual inputs; the matching recording devices are fed by buses B1, B2, B3. "Voicemeeter AUX Input" is bus B2, "Voicemeeter VAIO3 Input" is bus B3 (Potato). The app accepts only these two as the music cable, and captures "Voicemeeter Out B2" (older name "Voicemeeter Aux Output") or "Voicemeeter Out B3". The plain "Voicemeeter Input" (B1) is refused because it is the usual Windows sound device.
Steps: 1) In your media player choose "Voicemeeter AUX Input" as its output. 2) In Voicemeeter, find the strip that is the AUX input and turn on its B2 button (not B1). Press A1 on that strip too if you want to hear the music yourself in your headphones through Voicemeeter. 3) In Clear Mic, Music on, Music cable = "Voicemeeter AUX Input". 4) Keep the call app microphone on the voice cable only. Never make a Voicemeeter device or a cable the Windows default. Voicemeeter devices are refused as the headphone monitor. Not verified on real Windows.

## Music
Turn on Music, pick the Music cable and Headphone monitor, set the two levels. Ducking lowers music when you speak.

## Voice changer page
Open with the Voice changer button. Sections: Choose a voice, Self-monitoring, Voice details and licence, Advanced. Each section button reads "Open section: ..." or "Close section: ..."; press it to toggle. Self-monitoring only accepts a headphones device, never a virtual cable or the call route. Apply saves, Close or Esc leaves. Voices are copied by hand into %LOCALAPPDATA%\ClearMic\voices; the app downloads nothing. Until the engine exists, nothing is converted.

## Safety
If the computer is overloaded or backlog builds, Clear Mic stops the session. It never passes your raw microphone through. You hear a spoken stop message and a beep in your headphones. Check the Status box and press Start again. Close heavy programs: your laptop has 8 GB RAM.

## Problems
| Situation | Do this |
|---|---|
| Microphone or cable missing | Press Refresh devices, pick again. Check the cable is installed. |
| Echo | Use headphones. |
| Stopped by itself | Read the Status box, close heavy programs, Start again. |
| Need to report a problem | Press Export diagnostics. It saves a bundle on your PC. Nothing is sent. No audio is stored. |
| Clean up | Delete logs removes saved logs. |

## Quality / speed

In the Voice changer page, under the voice list, the box "Quality / speed for this voice" offers two profiles when the voice has both installed: "Quality, original full precision, slower" and "Speed, faster int8, slightly lower quality". Choosing one selects the matching pack in the list and NVDA reads the result. If the voice does not have that profile installed, nothing changes and the page says so; the app never switches profile by itself. The box is locked while a session is running. Press Apply to keep the choice for the next Start. Not yet verified on real Windows with NVDA.
