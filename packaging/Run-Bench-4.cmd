@echo off
setlocal
rem Clear Mic engine bench with 4 ONNX thread(s): synthetic signal, no audio devices.
rem Prints per-chunk milliseconds into bench-result-t4.txt next to this file.

set ROOT=
if exist "..\engine\contentvec_int8pc.onnx" set ROOT=..
if not defined ROOT if exist "%LOCALAPPDATA%\ClearMic\engine\contentvec_int8pc.onnx" set ROOT=%LOCALAPPDATA%\ClearMic
if not defined ROOT (
  echo Could not find the Clear Mic engine folder.
  echo Unzip this bench into your Clear Mic folder, next to the engine and voices folders,
  echo or install Clear Mic Full first, then run this file again.
  pause
  exit /b 1
)

set D=%TEMP%\ClearMicBench
if not exist "%D%" mkdir "%D%"
copy /y "%ROOT%\engine\contentvec_int8pc.onnx" "%D%\" >nul
if errorlevel 1 goto copyfail
copy /y "%ROOT%\engine\fcpe.onnx" "%D%\" >nul
if errorlevel 1 goto copyfail
copy /y "%ROOT%\voices\hicham-quality\netg.onnx" "%D%\" >nul
if errorlevel 1 goto copyfail

set RVC_ONNX_DIR=%D%
set RVC_ONNX_MODEL=rvc-v2-40k-onnx-w560-int8pc
set RVC_ORT_THREADS=4
set ORT_DYLIB_PATH=%~dp0onnxruntime.dll

echo Running the bench with 4 thread(s), 15 seconds of synthetic audio. Please wait...
"%~dp0engine-bench.exe" 15 > "%~dp0bench-result-t4.txt" 2>&1
if errorlevel 1 (
  echo The bench failed. bench-result-t4.txt has the error. Opening it now.
  start notepad.exe "%~dp0bench-result-t4.txt"
  pause
  exit /b 1
)
echo Done. Results are in bench-result-t4.txt. Opening it now.
start notepad.exe "%~dp0bench-result-t4.txt"
pause
exit /b 0

:copyfail
echo Could not copy the model files from %ROOT%. Run this file as a normal user, no admin needed.
pause
exit /b 1
