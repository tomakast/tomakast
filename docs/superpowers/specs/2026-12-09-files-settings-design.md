# Files settings: iCloud as a folder, list look, built-in preview on macOS

## Intent

The user asked for four changes to the Files settings page.

- iCloud Drive should be an ordinary pre-added folder of the index, as `~` is,
  rather than a switch of its own.
- Folders and Excluded should look like the lists on the Widgets and Hotkeys pages.
- Each entry's text "Remove" button becomes an icon button, as on the Widgets page.
- A setting lets macOS use the launcher's own preview (the Linux one) instead of
  Quick Look.

The preview setting is for people who would want it, and so the user can see the
built-in preview without booting Linux. It aims at parity with Linux, nothing more.

## Goals

1. **iCloud Drive is a Folders entry.**
   - `[files] roots` defaults to `["~", "~/Library/Mobile Documents/com~apple~CloudDocs"]`
     on macOS, and stays `["~"]` elsewhere.
   - The `[files] icloud` key, its switch, its schema entry and its tests go. The key was
     never released (it is not on `main`), so there is no migration.
   - The iCloud Drive entry stands for what the switch did: iCloud Drive and the public
     iCloud folders of installed apps (`iCloud Drive › Obsidian`). Finder shows those
     inside iCloud Drive.
   - Removing the entry stops indexing all of these.
   - A root inside iCloud Drive (`…/CloudDocs/Work`) is walked as a user root inside
     `~/Library`, as today. It does not bring the app folders.
   - The settings page shows the entry as `iCloud Drive`, which `shown_folder` already
     does.
   - The empty note "Nothing is indexed but iCloud Drive" goes, since iCloud is now in
     the list.
   - The Where menu's iCloud Drive choice still depends on whether cloud roots are
     indexed.
2. **List look.**
   - Folders and Excluded each become a group with its title and description as the
     group heading, above the box, as on the Widgets and Hotkeys pages.
   - Inside the box, each entry is one line: an icon, the shown text, and at the right a
     ghost, extra-small icon button with `Lucide::Trash`, tooltip "Remove", and
     accessible name "Remove <shown> from <list>". This mirrors `home-remove`.
   - The icons:
     - `~`: a home icon.
     - iCloud Drive and paths in it: a cloud icon.
     - Other folders: a folder icon.
     - Excluded name patterns: an asterisk icon.
   - The last line of each box holds the list's controls:
     - Folders: "Add Folder…" and the reset button while the file holds the key.
     - Excluded: the same, then the existing Name pattern field row.
   - The box lines keep the page search keywords they have today.
3. **Icon remove button.** Covered by goal 2. The Remove buttons on other pages (Hotkeys,
   Plugins, unrecognized keys) are not in scope.
4. **Built-in preview on macOS.**
   - A new key, `[files] builtin_preview` (bool, default `false`), is read on every OS and
     only has an effect on macOS. Its switch shows on the Files page on macOS only,
     titled "Built-in preview", with the description "Preview files in the launcher
     instead of Quick Look."
   - With the key on, the files module answers a preview on macOS as it does on Linux:
     - folder entries;
     - text, for text and code files;
     - images, PDFs and videos as a picture;
     - anything else as an info card with an icon, the size and the dates;
     - a not-downloaded file as the placeholder, reading nothing.
   - With the key off, the answer is `PreviewBody::System`, as today.
   - The launcher draws whatever the answer is, with a presenter on macOS that sends
     `PreviewBody::System` to Quick Look and every other body to the overlay. Whichever
     of the two is not drawing is hidden. The preview key, Space, follow, placeholder and
     Esc rules are unchanged.
   - A change of the switch applies to the next preview asked for, with no restart.

## Non-goals

- Anything more than Linux parity in the built-in preview.
- Turning Quick Look off on macOS by default.
- A Remove icon on pages other than Files.
- Showing the app iCloud folders as separate entries in the list.

## Approaches

- **iCloud.** The other option was keeping the switch and listing iCloud read-only in the
  Folders box. That fights the request for a removable entry and keeps two controls for
  one thing.
- **Preview dispatch.** The other option was swapping the presenter when the setting
  changes. The UI does not read `[files]`, and a dispatching presenter lets the module
  alone decide per answer. That is also what makes the setting apply with no restart.
- **Lists.** The other option was new layout primitives. The rows are `Row::custom` lines
  built like the Widgets page's lines (`widget_line`: face at left, controls at right),
  inside an ordinary titled `Group`. No layout change.

## What is left to the builder

- **Type detection on macOS.**
  - There is no shared-mime-info on macOS, so `MimeDb::system()` is empty there.
  - Decide what is text, image, PDF or video from the extension, through
    `kinds::kind_of_name`. Text means `TextCode`. Built: no sniffing of extensionless
    files; Linux goes by name too.
  - Pick the info card's icon the way the rows pick theirs on macOS.
- **Images.**
  - Use the Linux rendition path (the raster helper) if it builds and runs on macOS.
  - Otherwise use the thumbnail cache's large picture (`cached_for_preview`). For PDF and
    video, the thumbnail.
  - Built: renditions for PNG, JPEG, WebP and GIF (the helper ships in the app bundle).
    Other images, PDFs and videos use the module's own Quick Look thumbnail (512 px) once
    the screen's tiles have made one; otherwise they get the info card.
- **Exact icon names** from the bundled Lucide set.
