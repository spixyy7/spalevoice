@echo off
REM SpaleVoice, dev loop, by double-click. Same thing as `npm run dev`:
REM scripts\dev.mjs starts the Vite renderer on the first free port from 5190
REM and then runs `cargo tauri dev` against it.

REM Explorer starts a .bat in whatever folder the shell that launched it was in,
REM which for a shortcut is not this one. Without this, node is handed a
REM scripts\dev.mjs that is not there.
cd /d "%~dp0"

node scripts\dev.mjs

REM Explorer closes the window the instant the script exits, taking the error
REM message with it. Held open only on a failure, so quitting the app normally
REM does not ask for a keypress.
if errorlevel 1 pause
