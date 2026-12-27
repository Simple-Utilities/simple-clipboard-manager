# Simple Clipboard Manager

Windows normally remembers only the last thing you copied. This small program remembers the last 50, so you can paste any of them again. Press **Win + V** to see the list.

It replaces the clipboard history built into Windows. It is free, works without the internet and sends nothing anywhere.

## Install

You need 64-bit Windows 10. It has not been tested on Windows 11.

1. Download `simple-clipboard-manager-setup.exe` from the [latest release](https://github.com/Simple-Utilities/simple-clipboard-manager/releases/latest).
2. Open it. If Windows says "Windows protected your PC", click **More info**, then **Run anyway**. This appears because the file has no paid certificate.
3. Windows asks for permission and shows "Unknown publisher" for the same reason. Click **Yes**. You need an administrator's password if your own account is not an administrator.
4. Click **Install**.
5. Save your work and click **Sign out now**. The program starts when you sign in again.

It is installed for everyone who uses the PC. Items in the built-in Windows clipboard history may be lost, including pinned ones.

## Use

1. Copy text or pictures as usual, with **Ctrl + C**.
2. Click where you want to paste.
3. Press **Win + V**. A small window opens at the bottom right.
4. Double-click an item to paste it.

To find an older item, open the window and start typing a word from it.

**Pin** keeps an item until you delete it. Items that are not pinned are forgotten when you sign out or restart the PC.

**Clear all** removes everything except pinned items.

### Keys

| Key | What it does |
|---|---|
| Win + V | Open or close the window |
| Up / Down | Choose an item |
| Enter | Paste it |
| Shift + Enter | Paste only the text, without colours, fonts or other formatting |
| Ctrl + P | Pin or unpin it |
| Del | Delete it |
| Esc | Close the window |

## Good to know

- **Copied files are not kept.** Only text and pictures are.
- **Passwords:** many password managers mark what they copy as private, and such items are not kept. A password copied from anywhere else is kept like any other text. Delete it from the list if you do not want it there.
- **Where your items are:** pinned items are saved on your PC, encrypted for your Windows account. The others are only in memory.
- **Limits:** the latest 50 items, up to 200 MB in total, plus pinned items.
- **Where it cannot open:** the lock screen, the sign-in screen and the Windows permission prompt.

## Update or repair

Download the latest setup file and open it. Pinned items are kept; the others are cleared.

## Remove

1. Open **Settings > Apps > Apps & features**.
2. Choose **Simple Clipboard Manager**, then **Uninstall**.
3. Click **Remove**, then **Sign out now**. Until you sign out, Win + V does nothing.

This deletes the items of everyone who uses the PC, including pinned ones. The earlier setting of the Windows clipboard history is restored.

## If something does not work

- **Win + V does nothing after installing:** sign out and sign in again.
- **It still does not work, or only fails in some windows:** open the setup file again and click **Repair**.
- **Something else:** [report the problem](https://github.com/Simple-Utilities/simple-clipboard-manager/issues). Do not include private text in the report.

---

# Technical details

## What setup does

- Copies the programs to `C:\Program Files\Simple Clipboard Manager`.
- Registers the per-user service `SimpleClipboardManager`. Windows makes a copy of it for each user at sign-in, as it does for its own clipboard service.
- Adds the Task Scheduler entry "Simple Clipboard Manager Helper" for administrator windows.
- Turns off the Windows clipboard history with the policy `AllowClipboardHistory` = 0.

`/quiet` installs, updates or repairs without any window, and `/uninstall /quiet` removes. Neither signs anyone out. The exit code is 0 if it worked.

To turn the program off without removing it, run `sc config SimpleClipboardManager start= disabled` as an administrator, then sign out and in.

Pinned items are in `%APPDATA%\SimpleClipboardManager\pins.dat`.

## Administrator windows

Windows does not let ordinary programs see keys in, or paste into, programs running as administrator. When such a window comes to the front, the app starts `simple-clipboard-manager-helper.exe` through the Task Scheduler entry. It closes a minute after the last such window was used.

The helper runs under the system account in the user's session, with its privileges removed. It never reads the clipboard, opens files or stores keys. It pastes once per real Win + V, within 2 minutes, into the window that was in front at that moment.

## Recovery

Windows restarts the service 3 seconds after it crashes, is ended in Task Manager or stops with an error. If its window freezes, the app ends itself after about 40 seconds and is restarted. A crash loses items that are not pinned.

## Build

Written in Rust. Install Rust (`x86_64-pc-windows-gnu`) and MinGW-w64, put both on the PATH and run `build.cmd`. The setup file is written to `target\release`.

| Folder | Holds |
|---|---|
| `app/` | The service: history, window, pins |
| `helper/` | The helper for administrator windows |
| `setup/` | Installer and uninstaller |
| `common/` | Code they share, such as the Win + V hook |

To run the app without installing it, use `simple-clipboard-manager.exe --console [data folder]`. Stop the service first, as only one copy can run per session.

## Licence

Copyright (C) 2026 Simple Utilities

This program is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. If you share it, changed or not, you must share its source code under the same licence.

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) for the full text.

The programs also contain parts of other projects, listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
