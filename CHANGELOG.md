# Changelog

## 0.3.19

### Fixed

- On the Tsuta desktop, choosing **Make default** in Naver Whale’s Settings could leave you waiting for a Windows error that took 45 seconds to arrive. If Windows starts Settings without showing a window, Tsuta now offers to open Whale’s default apps page through Explorer. Confirm the browser change in Windows.
- Notification banners on the Tsuta desktop now appear at the top center. Click the banner to open the sending app, or **×** to hide just the banner. It stays visible while you hover. Classic tray balloons also respond to clicks.

## 0.3.18

### Added

- Click the speaker on the bar or **Output device** in Quick settings to choose where Windows plays sound. A check mark identifies the current device. Changing the default also changes the device for calls.
- **Scenery sounds** is on the speaker menu. Right-click the speaker to mute or unmute, and turn the wheel over the bar to adjust the volume as before.

### Fixed

- On the Tsuta desktop, if Windows reports that Settings failed to open while Naver Whale is in front, Tsuta offers to open Whale’s default app settings through Explorer. You can also go to **Tsuta Settings → Apps → Default apps**. Windows still asks you to choose the default browser.

## 0.3.17

### Fixed

- **Hidden icons** stays open while you use an app’s right-click menu and after you close the menu. Click outside the panel to dismiss it.
- On the Tsuta desktop, a short banner now identifies the app that sent a notification. Open the bell to read Windows notifications. Classic tray balloons also get a banner.
- Phone Link could close because it could not find the taskbar. It now opens on the Tsuta desktop, and clicking its tray icon brings its window forward.
- When Windows blocks a tray click to an elevated app, Tsuta can bring its single task window forward. It can also use the installed GIGABYTE Control Center launcher to restore a hidden window.
- A Store app that takes a long time to start no longer holds up other app launches.

### Known limitations

- Calculator, Microsoft Store, Media Player and Realtek Audio Console can still fail to start on the Tsuta desktop. GIGABYTE Control Center can be slow to start or stop responding after its window opens.

## 0.3.16

### Fixed

- While search read all drives, a single folder deleted in the meantime made it start over in a much slower way. It now skips that folder and keeps what it has read.
- On a busy PC, reading all drives could take longer than Windows remembers file changes, so search began again and again and kept using the processor. It now follows the changes while it reads and catches up at the end.

## 0.3.15

### Added

- Tsuta Win now tells you when a new version is out. A small mark appears on the bell, and the notifications panel shows the version with **See what’s new** and **Skip this version**. It checks GitHub once a day and never downloads or installs anything by itself. Turn it off with **Tell me about new versions** on the Tsuta Win page in Settings, or check there at any time.

### Improved

- Search saves only what changed instead of writing its whole index again, so busy drives cause far less writing. When files change without a break, it gathers the changes and uses less processor time. A new link to a folder no longer makes search read the surrounding folder again.
- Trellis uses less processor time when folders change continuously, and catches up when a column returns to view. It no longer queues every folder listing while a window is busy. Minimized windows stop drawing and release pictures and text they do not need.
- Large folders in Trellis keep their selection, regroup and reverse their order faster.
- The taskbar matches windows to pinned apps faster, and updates the clock and resource gauges without laying out the whole bar again. Selecting text on a screenshot avoids unnecessary image copies.
- Notepad responds faster after large replacements and long editing sessions, and searches Korean text in older encodings more quickly.
- Trellis uses less memory for large CSV previews, and spends less time numbering repeated names in ZIP files and checking whether an action can be undone.

### Fixed

- While files kept changing, search did not save its progress. Restarting then could make it read the whole drive again. It now saves regularly during such changes.

## 0.3.14

### Fixed

- Sound files set to open with the Windows Media Player app did nothing for up to 45 seconds on the Tsuta desktop, because that app cannot start without Explorer. Trellis, the desktop and Find now open these files in Tsuta Media Player when you have chosen it in place of the Windows one. Other default apps are unchanged.

## 0.3.13

### Improved

- Programs and Features, Uninstall or change a program and Installed apps now open the same Tsuta screen. Search and sort desktop apps, expand an entry for its details, and choose the action Windows offers. Tsuta asks first and checks the selected app again before handing it to its installer.
- Settings and Control Panel now show more device, accessibility, privacy, network and system information within the current theme. Additional mouse, keyboard and visual effects controls work in place. Device and software inventories load when you visit the relevant page. Explicit Windows links remain available for tasks that require Windows.

### Fixed

- Exact settings commands in Start and Run now lead to the corresponding Tsuta page, including control appwiz.cpl. Repeated requests reuse the settings panel. An explicit startup-app link no longer sends you back to the same page.
- Status icons can appear even when their app does not handle clicks. When the Tsuta desktop regains the notification area, it asks apps with missing registrations to restore their icons without repeatedly notifying apps already present.
- When opening a download's location, Trellis now covers a verified Explorer window earlier and retries a frame that was not ready. A file picker also keeps its cover if Windows resets the frame during layout.
- On high-DPI desktops, a two-line filename could cover the top of the icon below it. Tsuta Win now asks Windows to size the grid for the current display and icon size. Aligned icons stay on their own monitor, with space for their names. Windows display settings are unchanged.

## 0.3.12

### Improved

- At sign-in, Tsuta Win reserves the taskbar area while the drawing device starts. Background checks for system settings and folder colours wait until the first drawing pass.
- The desktop reuses its folder interface across icons. It can restore positions as soon as the visible items match the saved layout. If items are missing or new, it waits for the usual placement pass.
- Search saves a large index in file order after files are removed, using less temporary memory and calculating the checksum without a second read. Existing search data and folder bookmarks keep the same format.
- Ordinary typing skips input language checks for keys that cannot change the language. Plain Tab and grave accent need fewer modifier checks. Shortcuts and language switching remain available.
- The volume mixer and Sound settings show one row per app on the current output. Changing its volume or mute setting updates all its sessions. Adjusting master volume no longer queries each idle session.

### Fixed

- The desktop keeps the original icon positions across temporary resolution and scale changes. It discards late wallpaper frames from a previous monitor layout.
- Trellis, system tools and taskbars follow display changes without applying a new scale to old window bounds. Restoring a workspace respects the space reserved for the taskbar.

## 0.3.11

### Added

- In the Tsuta shell, use Win+Shift+S or Print Screen to copy a rectangle, window or monitor to the clipboard. Press Esc to cancel.
- Trellis opens external folders and Win+E in separate windows by default. The main window keeps its saved tabs. Turn on **Open external requests in tabs** to use a single window instead.
- Trellis handles standard Windows Open, Save As and folder dialogs in apps as well as browsers. Alt+W returns to the original dialog for format options.
- Task Manager shows app icons, groups related processes and supports searches by process ID and session. Select a performance graph for a larger view.

### Improved

- Desktop settings, Start search and Run open matching Tsuta pages, including Display and Control Panel. Advanced actions identify when they need a Windows editor.
- Sign-in starts the bar while desktop icons and the tray are loading. A second launch can no longer start another desktop at the same time.
- The bar samples CPU, physical memory and GPU together once per second while visible. Task Manager uses the same interval. A missing GPU reading is distinct from zero.
- Search recognises more registered apps and system tools, including User Account Control settings. Background indexing limits parallel scans and combines repeated change notifications.

### Fixed

- On supported drives, undo checks the file change journal so a quick edit with the same size and timestamps is not mistaken for the original copy.
- Ctrl+Shift+Esc restores an existing Tsuta Task Manager window and requests focus. Launching another app no longer holds up window switching.

## 0.3.10

### Fixed

- Small folder updates no longer rewrite a large search index after each scan. Search results update immediately. Tsuta saves the changes together, keeping the last saved index and its journal position in sync.
- Fixed a crash when a new window thread started drawing after the previous thread had shut down.

## 0.3.9

### Improved

- Large file searches use less memory while the index refreshes. Tsuta writes the updated index in batches and keeps the last verified copy available until the replacement is ready.
- The NTFS reader shares folder prefixes instead of keeping a full path for every directory. Access checks and the saved index format stay the same.
- Repeated file renames reuse storage. The file watcher continues listening during a scan and catches up on affected folders if too many events arrive at once.

## 0.3.8

### Fixed

- Trellis remembers open tabs, split views and the selected tab across a Windows restart when it stays in the tray. Quitting Trellis yourself still respects your startup preference.
- When Tsuta Win runs the desktop, it draws the selected wallpaper directly, even if Windows Explorer is not running. Monitors of the same size share a single image. Repeated display notifications no longer reload an unchanged scene.
- At sign-in, desktop icons with saved positions take priority over newly discovered icons. Moving an icon yourself still updates its position.
- The weather display keeps its width as readings change, so nearby taskbar controls stay in place.
- Upgrades check that the file index reader stays running and retry a failed start without waiting for another sign-in.
- Returning from Windows Settings follows the window opened by Tsuta Win if Windows moves it into a new frame during startup.
- Concurrent shell menu commands share the process reference until the last command has finished.

## 0.3.7

### Fixed

- CPU and memory indicators stay in place while the GPU meter starts or waits for a reading. The taskbar keeps the first GPU sample even if it arrives before the CPU figures.
- Reduced a brief flash of the Windows frame when a browser's Save As dialog receives focus during startup.

## 0.3.6

### Fixed

- Kept taskbar icons in place across brief window and tray changes. Short focus changes no longer hide the whole bar, and opening a panel on one monitor no longer repaints every bar.
- Window previews now line up with the app icon on secondary taskbars, including when moving between monitors showing the same app. Empty space to the left no longer activates the first app.
- Pinned and hidden tray icons use app names instead of numbered placeholders. Slack keeps its name when the workspace or notification status changes. Window previews and the switcher also fall back to the app name when a window has no title.
- Reduced flashes of the Windows file picker when opening, saving or cancelling in a supported browser. Trellis can cover the picker before its first visible frame and keep it covered while it closes. Windows still handles errors and overwrite prompts.
- Reduced flicker when showing a download in its folder. Tsuta Win now watches for a new Explorer window earlier and keeps it covered if Windows redraws its frame during the handoff.

## 0.3.5

### Changed

- Trellis now appears on its own in supported browser file dialogs. **Open**, **Save** and **Select folder** confirm the choice directly. Opening a file can start an upload immediately. Press **Esc** to cancel, or choose **Use Windows** (Alt+W) to work with the original dialog.
- Windows still handles file restrictions, errors and overwrite prompts. If a dialog changes while you choose, Trellis returns control without confirming it.

### Fixed

- When a browser shows a download in its folder, Tsuta Win now covers the new Explorer window during the handoff to reduce flicker. It closes that window only after Trellis confirms the location and selection.

## 0.3.4

### New

- When **Open folders in Trellis** is on and Tsuta Win is running, Trellis also helps choose files, folders and download locations in supported Windows browser dialogs. It recognizes browsers registered with Windows, including per-user installations, without changing the default browser.
- Pick files from the same folder with Ctrl or Shift, or edit the suggested download name. **Continue** fills in the original dialog. Review the selection there before opening or saving. Press Esc or return to Windows to use the original controls instead.
- Browser pages, automatic downloads and nonstandard pickers stay with the browser. The browser still checks file types, asks before overwriting files and handles the transfer.

## 0.3.3

### New

- Hover over an app on the taskbar, then pause over one of its thumbnails to see the window in place without switching to it. Move away to dismiss the preview or click to switch. Minimized windows show their restore position without opening.
- Each thumbnail marks its monitor when you have more than one display. If the windows don't fit in one row, use the wheel or the arrows to see the rest.

### Fixed

- The preview strip now refreshes when a window opens or closes. A press that ends over a different thumbnail or its close button no longer acts on the wrong window.

## 0.3.2

### New

- Trellis now has a tile view. Choose the grid next to the path or press Ctrl+3 to switch between tiles and columns. The choice stays with you when you reopen Trellis.
- The up arrow beside the path and Alt+Up take you to the parent folder. Go up from the root of a drive to This PC, also available under Locations. Open a drive or check its free space there.
- Win+I opens Tsuta Settings while Tsuta Win handles Windows shortcuts. Search settings and Control Panel items, change sound and brightness, see storage and power information, and try display modes. A display change reverts after 15 seconds unless you confirm it for this session. Some controls still open the corresponding Windows page.
- Browse eight Control Panel categories, adjust pointer and keyboard behavior, and find installed desktop apps by name or publisher. The app list loads only when you open it.
- Setup registers Tsuta Notepad for .txt, .log, .md and .markdown. When a choice is still needed, the last page of Setup offers to open Default apps. Windows keeps your existing choices until you change them.

### Fixed

- The Tsuta desktop restores icons together, checks the spacing of the current grid and repaints late arrivals. Finishing a desktop selection also repaints the area of the drag, including a marquee that shrank before release.

## 0.3.1

### Tsuta Notepad

- Markdown files open as a formatted document. Switch between the preview and the source with Ctrl+Shift+V, or keep them side by side with Ctrl+Alt+V. Plain text still opens in the editor.
- File > Default apps shows whether Tsuta Notepad opens .txt, .log, .md and .markdown files by default. Choose a default for each in Windows.

### Desktop and tray

- When Tsuta Win replaces Explorer, each monitor now repaints its own wallpaper. Dragging a selection or moving an icon no longer leaves the old image behind. Minimized windows stay on the bar.
- The desktop follows Windows desktop icon settings. Turning on the Tsuta desktop no longer puts Home, Gallery and other hidden items on it.
- The USB button keeps its picture and its place among your tray icons when you switch desktops. If Windows has no saved picture, a USB drive with a check mark takes its place.

### Icons

- The folder color you choose in the wallpaper pane now applies to Home, Gallery, This PC, Network, Libraries, your user folder, Control Panel, Linux and both states of the Recycle Bin. Choosing the original icons restores the previous pictures.
- Each of the eight tools has its own icon in the Start menu, on its window and on the bar.

## 0.3.0

### New

- Right-click the leaf and open **In place of Windows** to choose which parts of Windows Tsuta Win takes over. Every switch starts off, Windows asks an administrator where it is needed, and **Turn all off** followed by **Apply** brings everything back. Removing Tsuta Win does the same.
- Replace the Explorer desktop and taskbar. Tsuta Win then starts at sign-in in place of Explorer and draws the desktop with your icons on every monitor. Hold Shift while you sign in to start Explorer for that session. If Tsuta Win ends unexpectedly twice within a minute, Explorer comes back by itself. Virtual desktops and some Store apps need Explorer, so they do not work while this is on. For Windows Settings, Tsuta Win switches to Explorer and offers to come back.
- Turn off Windows Search. The search of Tsuta Win keeps working.
- Search NTFS file tables to find files on every NTFS drive of the PC. The folders of other accounts stay out of the results. The first index is built in the background and can take several minutes on a large drive.
- Type text: or 내용: before a word to find it inside text, PDF and Office files.
- Eight tools share the look of Trellis, in light and dark, in English and Korean. Choose the ones that open from Tsuta Win and Trellis in place of those of Windows. Other programs keep opening the tools of Windows.
- Notepad opens files of several gigabytes, keeps encodings and line ends, brings back unsaved tabs and replaces with regular expressions.
- Task Manager shows processes, performance, startup apps, users, details and services. It ends and restarts programs and sets efficiency mode, priority and affinity.
- Registry Editor searches keys, values and data, and imports and exports .reg files.
- Event Viewer reads the logs of Windows, Device Manager lists the devices and Disk Management shows disks and partitions. Disk Management leaves the system, boot and recovery partitions alone.
- Calculator has standard, scientific, programmer, date and unit modes. Media Player plays sound and video with subtitles, playlists and a small window.
- Choose Notepad, Registry Editor and Media Player for your files in Windows Default apps.

### Faster

- The search answers sooner, and a large index is built with less work.
- Trellis shows the names of a large folder sooner and draws thumbnails with far fewer reads.
- On a hosted Windows Server 2025 machine with 2 cores, median of 7 runs each. Win+E to the first visible name took 83 ms with Tsuta Win and 856 ms with Explorer. Copying 512 small files took 87 ms against 936 ms, unpacking them 78 ms against 837 ms.

## 0.2.2

### New

- While Tsuta Win replaces the taskbar, the right-click menus of the desktop and its icons follow the light or dark theme. Open the menu with the Menu key or Shift+F10, too. Shift+right-click opens the Windows menu. The menu of the leaf turns this off.
- Choose Properties in this menu to see a file, folder or shortcut in a small Trellis window.

### Fixed

- After Tsuta Win is removed, folders on the desktop return to the Windows picture right away.
- Pasting from the clipboard list waits a moment until the window is ready, so a paste does not get lost.

## 0.2.1

### New

- The leaf, Alt+Space and the Windows key open At a glance right below the bar. Start typing and the results of the search appear in the same place. The clock opens the calendar.
- While Tsuta Win replaces the taskbar, the Windows key opens At a glance. Other shortcuts with the Windows key work as before.
- Click the network or Bluetooth icon on the bar for quick settings. Join Wi-Fi, pair devices, connect headphones or a VPN, share your connection as a hotspot, and set the brightness of each monitor and the volume.
- Click the bell to read notifications by app, open the app or clear notifications. A calendar below them shows the month and the appointments of the day you choose. Screen sharing hides the messages and the calendar.
- Clear one notification, all of an app or everything, as fast as you like. The middle button and Delete clear too. **Undo** takes the last step back for a few seconds.
- Connect Google Calendar and Talk Calendar of KakaoTalk. Their appointments stand in the same lists as your own, and you choose where a new one goes. You need an app key of your own from Google or Kakao, and the pane shows the steps.
- While Tsuta Win replaces the taskbar, Win+N opens the notifications and Win+A opens the quick settings of the bar. The menu of the leaf turns this off.
- While Tsuta Win replaces the taskbar, more keys open its own panes. Win+R runs a command and remembers it, Win+S and Win+Q search, Win+V shows your clips, Win+1 to Win+0 open the apps of the bar and Win+Ctrl+1 to Win+Ctrl+9 go to a desktop.
- Right-click an app on the bar for its pinned and recent files and its tasks. The menu also runs the app as administrator, shows where its file is and ends an app that hangs. Drop files on an app to open them there.
- Turn the wheel over the bar to change the volume of the PC. The picture, scenery and desktop buttons keep a wheel of their own.
- Click the arrow beside the tray icons to see all of them, and pin the ones you want on the bar. The arrow carries a dot when a hidden icon changed. Network, Bluetooth and sound have their places on the bar, so the list leaves them out.
- The USB icon stands on the bar as soon as something is plugged in. Click it to open a drive or to eject a device. When a program still uses the device, the bar tells you which one.
- Click the CPU, RAM and GPU rings to see which programs use them, and end one that hangs. The second tab turns startup programs on and off.
- Tidy the windows of one monitor or of all monitors in one step. Drag a window to another monitor in the same pane, or switch, add and close virtual desktops there.
- While Tsuta Win replaces the taskbar, it also splits the screen in its own theme. Hover over the maximize button, press Win+Z, use Win with the arrow keys or drag a window to the top, a side or a corner. Live previews offer the next window for the empty space, and a shared edge resizes both windows. The menu of the leaf turns this off.
- Capture an area or a window or record the screen from the bar.
- The search opens 62 pages of Windows Settings and 16 Windows tools by name. It also empties the Recycle Bin, ends a program and sets the brightness, as in "brightness 40".
- Turn on **Use as wallpaper** to show the selected scene on every monitor. Turn it off to restore your previous wallpaper.
- Change the wallpaper from the bar. Click the picture icon to choose a scene, or turn the wheel over it to go to the next one. The last tile brings back your previous wallpaper.
- Switch between light and dark with the half-filled circle on the bar. The wallpaper pane shows the same choice at the top, together with **Follow Windows**.
- A scene brings its sounds along. Play or pause them with the button beside the picture icon, and turn the wheel over it to change their volume. Once you pause them, other scenes stay silent too.
- Scenery sounds repeat until you pause them. **Fade out after an hour** is still there and now starts off.
- The scenes are now drawn in 4K.
- Alt+Tab groups the windows by app, with live previews and a small map of the monitors. A quick tap goes back to the app before. While you hold Alt, choose a window with the arrow keys or its number, bring it to this monitor with Shift+Enter or close it with Delete. Alt+` goes through the windows of the app in front. The menu of the leaf turns this off.
- Turn on **Use this theme in Windows** to give Explorer, Settings and title bars the colors of Tsuta Win. Turn it off to restore your previous colors.
- Choose one of eight colors for **Folder icons** in the wallpaper pane to draw the folders of Windows like those in Trellis, in Explorer and on the desktop. Windows asks an administrator once. The last choice brings the original folders back.
- The bar is lower and clearer, has round corners and leaves more space between icons.
- Pinned tray icons stand closer together, so more of them fit on the bar.
- A click on the bar closes an open pane, as a click anywhere else does.
- Browse installed WSL distributions and cloud folders in Trellis, and open portable devices in Explorer.
- Open a selection of Trellis in VS Code or start a terminal as administrator.
- Give local folders one of eight colors in Trellis and restore their original icons at any time.
- Press Alt+Enter in Trellis to see file, folder and drive properties, rename an item or change and undo read-only and hidden attributes.

### Fixed

- The search finds every program of the Start menu, by its Korean and its English name, also right after an update.
- Pressing the Windows key several times in a row, or Win+N and Win+A while a pane is open, no longer brings up the panes of Windows.
- Tsuta Win needs far less of the processor when a program animates its tray icon.
- Trellis gives memory back a few seconds after its window went to the tray.
- The bar stands at the upper edge when the taskbar of Windows is there too.
- Tray icons show the picture the program shows right now, with its dot for unread messages, also on Windows 11 26H2. Clicks and double clicks reach the program directly.
- Programs that start together with Tsuta Win no longer miss their tray icon.
- Each tray icon appears once, with its own picture and pin, and its menu opens even if Explorer was busy when Tsuta Win started.
- When a program has put its window away beside the clock and wants you to look, as messengers do for a new message, its tray icon and its pinned app carry a mark until you open it.
- Win+E and new folder windows open in Trellis on Windows 11 26H2.
- Shortcuts also work with an on-screen keyboard and with programs that remap keys.
- Programs that ask Windows whether they may show a notification get an answer again.
- The sound list shows the icon of a program that plays without a window.
- Icons of programs have clean edges. Bright broken lines around them are gone.

## 0.2.0

Tsuta Win and Tsuta Trellis now come in one download for Windows 11. An existing installation of Trellis 0.1.x keeps its folder and settings.

### Tsuta Win

- A glass bar puts your apps, windows, tray icons, weather and media controls along the top of the desktop.
- Click the clock for Full sheet. Paste an earlier clip, pin a picture, write a memo, give a task a due time or leave a note on an appointment.
- Click the speaker for Scenery sounds. Mix the sounds of five places, from rain on a greenhouse roof to a tram passing the hill.
- Click the leaf or press Alt+Space to find files and apps, calculate a sum or make an appointment.
- Save a desk in Pick up work and return to it later. Turn on the optional local record to look back over the last 30 days.
- Arrange windows in Tidy windows and undo the layout in one step.
- Drop files, pictures and text into Drawer and collect them in a folder or ZIP. Moments offers a place for a download, transfer controls, text from the screen and a choice of which action to undo.
- Starting with Windows, replacing the taskbar and opening folders in Trellis are all optional. On a new installation they start off.

### Tsuta Trellis

- Select several files and press F2 to replace part of their names or number them. Check the new names before you apply them.
- When a file is in use, see which program has it open.
- Send the selection to Drawer with Ctrl+Shift+D.
- Choose whether folders and drives open in Trellis and whether Win+E opens a Trellis window. You can change each choice separately.

## 0.1.1

- An update opens your tabs again and leaves a maximized window maximized.
- The mouse wheel goes through the files of the preview, and reads a long document to its end before the next one.
- While you drag files, a label beside the mouse names the folder and says whether they are moved or copied.
- The window stays bright on PCs without a graphics card, such as virtual machines.

## 0.1.0

The first public version.

- Folders open side by side in columns, and a branch connects the ones you chose.
- Previews of PDF, Word, PowerPoint, Excel, HWP, HWPX, OpenDocument, RTF, EPUB, Markdown, code, pictures, archives and fonts, with a large view on Space.
- Grouping by file type or date, a map of what takes the space, and search in names and contents.
- Copy, move, rename and delete with undo, pause and clear answers to conflicts.
- Favorites in your own order, tabs, two panes, tags, tray icon and the shortcut Win+Alt+E.
- Light and dark glass, in English and Korean.
- An installer for your own account and a portable archive.
