# Changelog

What changed in each release of MemoCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/MemoCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.MemoCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.40 (2027-01-02)

**Fixed**

- With the phone on its side and the keyboard open, the text of a memo no longer pushes the buttons out of the window
- With the phone on its side and the keyboard open there is only a low strip left for the app. The field you type in now stays in sight there in more cases, also with very large text
- When a server sends the app on for a file to another server, that one is no longer told the address the app came from
- A newer library for the connection with the phone's keyring, where the app keeps its keys

Tested on a PC with the phone's system and made-up memos: voice memos recorded, attached and discarded, the editor in a low window; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.39 with a PIN, a wrong and the right PIN, five starts while locked. Not tried: a real Memos server.

## v1.0.39 (2027-01-01)

**Files you take out are gone from the server too.** When you took a file out of a memo while the server couldn't be reached, or right after it was sent and no answer came, it stayed on the server for good. MemoCtrl now remembers it and deletes it at the next sync, also after the app was closed.

**With large text**
- The question "Keep this as a draft?" shows its buttons whole; in French one was cut off
- The title of the editor and the words "Password" and "Access token" on the sign-in page fit, in every language
- A long message at the bottom keeps its first and last line. In German, French and Dutch, long words in messages are split where they should be

Seen on a PC with the phone's system and a made-up server: a file taken out while the server was away, the app closed, and the server back: deleted once, the other files untouched; the same after a lost answer; a server that refuses to delete: the memos still synced, without a message at every sync; the saved memos opened by this version and the one before, both ways; the question, the sign-in page and the editor in German, French and Dutch with larger text; 24 pages in German and French on a screen of 360 points; 400 starts, half of them on one processor core and half of them with the app lock on. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: taking a file out while the server is away.

## v1.0.38 (2027-01-01)

**Pictures**
- In the memo list and in an open memo that was longer than the screen, attached pictures had no height, so you didn't see them. Now they are there, each as a square. This was so since the first version
- The page no longer jumps while pictures load, and a picture that can't be loaded leaves an empty square
- Files that were added in the same second keep the same order every time

**Drafts**
- "Keep draft" now keeps the pictures, files and voice memos you added, too. They are there again when you write a new memo, and once you post it each one is on your server once
- "Move memos to a server" threw away an unposted draft when the server account had a draft as well. Now both become one draft, with the files of both
- A file you take away again while it is still being sent, or whose answer got lost, no longer stays behind on your server

Seen on a PC with the phone's system, with a made-up server and what it was sent: a draft with a picture and a voice memo, kept, opened again and posted; one whose files were taken away one by one; one thrown away; one that the app lock interrupted; two drafts that became one; the question about the draft in four languages and in twice the text size; pictures of three shapes in the list, in a long memo and on the attachments page; 24 pages in German and French, and attached pictures, on a screen of 360 points; 400 starts. Only in automatic tests: a file taken away while it is being sent, and one whose answer got lost. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: pictures and drafts

## v1.0.37 (2027-01-01)

**A recording or file is no longer lost when the app lock comes.** In earlier versions, if the app lock closed MemoCtrl while you were recording a voice memo, the recording was gone. The same happened to pictures and files you had added to a memo that wasn't saved yet. Now they are there again with your text when you open the memo after unlocking. If the memo was deleted on another device meanwhile, text and files become a new memo. What was lost before can't be brought back.

**The microphone.** Opening or closing it can take a moment; MemoCtrl goes on working meanwhile. When you leave the app or it locks in that moment, nothing is recorded.

**Settings saved for the first time are always kept.** Rarely, a file that was read at the very moment it was first saved counted as unreadable until the next start. That was found in a test, never seen in the app.

Seen on a PC with the phone's system, a made-up server and a made-up microphone: the lock while recording in a new memo, in a saved one and in one deleted elsewhere; posting and discarding afterwards; a sound service that is missing, hangs or has no microphone; pages in German and French on a screen of 360 points, also with larger text; starting with the app lock's file cut short, missing and damaged: MemoCtrl stayed locked; 400 starts, half of them on one processor core and half of them with the app lock on. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: recording.

## v1.0.36 (2026-12-31)

**Screen readers no longer end the app.** When a memo with a link in it was changed or closed while a screen reader was on, MemoCtrl could end by itself a moment later: GTK entered such a link twice, and the second entry pointed nowhere once the text was gone. It is entered once now. Nothing changes when no screen reader is used.

**Voice memos when the sound service is stuck.** With a sound service that does not answer, MemoCtrl could stand still while starting or ending a voice memo. Now it says "Couldn't record" after about two seconds, also when there is no microphone at all (before, "Stop and attach" then attached nothing and said nothing). When the sound stops coming in the middle of a recording, what was said until then is attached.

**Fixed: a rare crash.** MemoCtrl could, rarely, close by itself while a window to save a file closed.

Seen on a PC with the phone's system and a made-up server. The reader was a test program that reads the pages the way a screen reader does: 1.0.35 ended after a memo was edited, this version did not. The sound service was a stand-in: none, one that does not answer, one without a microphone, one that stops partway, and a normal one (the recording was whole). A settings file saved, cancelled and replaced, and every page in German and French on a screen of 360 points. On a Fairphone 6: the update from 1.0.35 with a PIN, a wrong and the right PIN, five starts, and a recording attached, made from a test tone. Not tried: a real microphone, a real screen reader on the phone, a real server, and a reader whose very first question to the app is what's under the finger, on a link; that may still go wrong.

## v1.0.35 (2026-12-31)

**Fixed: the menu of a memo with the phone on its side.** The menu was higher than the screen, and the last lines couldn't be reached. It now scrolls, and the close button stays in sight.

Checked on a PC with the phone's system and made-up data: the menu opened upright and on its side, turned while it was open, scrolled with a (simulated) finger to the last line and dragged shut, in English and German, at normal and twice the text size. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts, and the menu in a window as large as the turned screen. Not tried: turning the phone itself, a real finger on the screen.

## v1.0.34 (2026-12-30)

**Fixed:** turning the app lock off could lose a sign-in saved at that very moment. It is now kept.

**Fixed:** with very large text the page to add a server was wider than the screen in German.

**Better with large text:** the titles of pages keep their words whole, and so do the words in empty text fields.

**Better in German:** dates have their dot: "30. Dezember".

Checked on a PC with the phone's system and made-up data: the app lock turned off while a sign-in was saved again and again; the pages in German and French with large text and long names; the app lock turned on and off with both keyring services; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts. Not tried: a real finger on the screen.

## v1.0.33 (2026-12-30)

**Fixed:** in an open memo with a check list, the items were pulled apart down the whole page.

**Fixed:** when your sign-in isn't in the phone's keyring any more, MemoCtrl says so and fills in the server's address and your user name. Before, it looked as if you had never signed in. Your memos are there again after you sign in.

**Fixed:** a PIN typed while the phone asks for the keyring's password now says "Waiting for the keyring", and MemoCtrl opens by itself after the answer.

Checked on a PC with the phone's system and made-up memos: the sign-in taken out of the keyring, signed in again, restarted; the keyring's password asked and answered late, also with a PIN typed in the meantime, with both keyring services; a check list opened at two text sizes; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated from 1.0.32 with an app PIN, a wrong and the right PIN, five starts. Not tried: a real server, a real finger on the screen.

## v1.0.32 (2026-12-30)

With the phone on its side, the page for your PIN goes back to its top after a wrong PIN, so you see "Wrong PIN" or how long to wait. Before, that text stayed out of sight when you had scrolled down to the lower digits. Checked on a Fairphone 6 with made-up data and a test build of the same code: updated from 1.0.31 with a PIN, a wrong PIN refused, PIN changed, after a restart the old one is refused and the new one opens. On a PC with the phone's system: the lock page on its side at two text sizes with wrong PINs, the wait and the right PIN, and 100 starts with and without a PIN. Not tried: turning the phone itself, a real finger.

## v1.0.31 (2026-12-30)

**Fixed:** a tag with a long name shows its name beside the buttons, over two lines if needed. Before, it lay under the buttons.

**Fixed:** a damaged JPEG XL picture in a memo could keep the phone busy until MemoCtrl was closed. JPEG XL pictures and drawings (SVG) in memos are no longer shown: in their place stands "Can't show this picture". The files themselves stay as they are.

Checked on a PC with the phone's system and a made-up Memos server: tags with long names at normal and large text, signed in, with the buttons at the top tapped; "Forgot PIN?" refused and confirmed; 400 starts one after another, half of them with the app lock on and half on one processor core; memos with a damaged JPEG XL picture, an SVG drawing and ordinary JPEG, PNG and WebP pictures; the pages in German and French with large text. On a Fairphone 6: updated over 1.0.30 with an app PIN, and "Forgot PIN?" refused and confirmed with a stand-in for the phone's question. Not tried: a real Memos server, the phone's own password question with a real password, and a real finger on the screen.

## v1.0.30 (2026-12-29)

**Changed:** "Forgot PIN?" on the lock screen asks for your phone's password before it deletes anything. A wrong password, or closing the question, deletes nothing.

**Fixed:** with a keyboard, Enter on the PIN page always gives the PIN. Before, it could press a number button instead.

**Fixed:** with large text, page titles and headings go over two lines, and long place names on a memo are shown whole or end in "…".

Without a server, the page for saved views now says that it needs one. The calendar writes the date in German the German way, and the privacy text names every server the app talks to.

Checked on a PC with the phone's system: "Forgot PIN?" with a wrong and a closed question, with a fingerprint during the question, and with two taps at once (nothing was deleted each time), and confirmed (the memos on the phone and their keys were gone, and the app started new). On a Fairphone 6: updated over 1.0.29 with an app PIN, and "Forgot PIN?" refused and confirmed with a stand-in for the phone's question. Not tried: the phone's own password question with a real password, and a real finger on the screen.

## v1.0.29 (2026-12-29)

Pulling the list down with a finger now syncs, on Memos and in Explore; before, it did nothing. A page or list also scrolls when you start on a tag, a link or the text of a memo, and scrolling no longer opens the tag or link under your finger. In the picture viewer a finger goes to the next picture, a double tap zooms in on that spot, and a zoomed picture can be moved. A drag to the right on the map of your memos stays on the map; from the left edge you still go back. Tested with a real touch on a PC with the phone's system and a stand-in for the server. On a Fairphone 6 the viewer, the map, the lists and the update from 1.0.28 with PIN unlock and a restart were checked, with a mouse pointer instead of a finger.

## v1.0.28 (2026-12-29)

A memo that is changed, for example by ticking a box, no longer leaves its old card in memory (24 changes: 5 MB before in a test on a PC, now 0.2). A long memo scrolls along while you type, and in a low window (the phone on its side, with the keyboard open) the search field stands at the top, empty pages scroll, and the field you type in comes back into sight when you turn the phone. Long notices wrap instead of being cut off. Tested on a PC with the phone's system and a stand-in for the server, at normal and double text size; ticking boxes, a memo's menu, a long memo, and the update from 1.0.27 with an app PIN and a restart were also checked on a Fairphone 6.

## v1.0.27 (2026-12-28)

**Fixed: a long memo stays whole after you turned the phone.** In large text its last line could be cut off after turning the phone sideways and back. The answers of a question and long lines are whole in large text too. The app lock's PIN is kept more carefully: when the phone's storage is full or its keyring doesn't take a new PIN, MemoCtrl says so and your old PIN keeps working, and your PIN, sign-in and memos on this phone stay when the phone's keyring service, gnome-keyring, is replaced by its successor oo7. A keyring item that is there twice or lost no longer locks you out of what is on this phone. A rare case in which the app wouldn't have opened is gone; it was found in another Ctrl app and never seen in MemoCtrl. Tested on a PC with the phone's system and a made-up server: all of this, a full storage, "Forgot PIN?" and 100 starts in a row. On a Fairphone 6: the update from 1.0.26 with a PIN and a memo from before. Not tried: a real Memos server, a real finger, and turning the phone itself.

## v1.0.26 (2026-12-27)

A message now shows on the sheet that is open instead of behind it. Adding or removing a linked memo keeps a link that was added on another device in the meantime, and changes nothing when the server's list couldn't be read in full.

## v1.0.25 (2026-12-27)

In light mode the Close and Share buttons over an opened picture were nearly invisible, dark on black. They are white now.

- Leaving Settings while MemoCtrl asked for your finger could still turn fingerprint unlock on. The question now ends when you leave the page. (Seen on a Fairphone 6 with a stand-in fingerprint reader; not tried with a real finger.)
- When the first picture of a memo couldn't be shown, a tap on another one could open the first, going by the code. The one you tap opens now.
- A picture that says it is larger than 110 megapixels (65 when it comes from another website) isn't opened any more; you read "Can't show this picture". A small file can claim any size, and opening it could take all of the phone's memory, going by the code.
- **Changed:** drawings (SVG) from other websites, such as the badges on project pages, aren't shown any more: "Can't show this picture" stands there. Such a drawing can hold a picture of any size.
- A screen reader says what the account button is, not only its letter.

## v1.0.24 (2026-12-26)

Memos and photos:

- A memo with a photo that was deleted on another device and changed on this phone comes back with its photo. Before, the memo came back without it.
- When a photo was removed from a memo on another device and you changed the text here meanwhile, that memo could no longer be saved to the server: every sync was refused. Now a photo that is missing there is sent again from the copy on this phone, or left out when there is no copy.

Both found in tests against a stand-in server. How Memos 0.25 and 0.26 answer in the second case is by reading their code.

Signing in: when Memos no longer accepts your sign-in, MemoCtrl tells you once and stops sending it. It tries again when you sync by hand, after a new sign-in or when you open the app again. A page of a Wi-Fi network or a proxy in between doesn't count as a refusal: then it just goes on trying.

Better:

- Pages and buttons fit the screen with very large text in German and French, the sign-in page too, and longer descriptions aren't cut off after a few lines.
- The dots of a long PIN stay on the screen.
- A screen reader reads the delete key of the PIN pad by its name.
- The corners of a long message no longer cut into its words.

Security: stricter checks when you change the PIN, turn on the fingerprint or turn off the app lock. When a finger is added to the phone or removed, the app asks for the PIN. If you use the fingerprint, MemoCtrl asks for the PIN once after this update.

Tried on a Fairphone 6 with a stand-in server and a stand-in fingerprint reader, with the update from 1.0.23; the PIN, the memos and the settings stay. French, the names for a screen reader and the refused sign-in on a PC with the phone's system. Not tried: a real Memos server, a real finger.

## v1.0.23 (2026-12-26)

A memo that was changed on two devices no longer loses either text. What you wrote on this device stays in its memo, with its files; the text from the other device becomes a second memo, and MemoCtrl says so. Before, saving or autosave on this device could replace the other text, and after a sync your own text was the one that moved to a new memo.

- This also goes for a draft that the app lock kept: it comes back when you open the memo again.
- The note about a second memo waits until you can see it: after unlocking, when you return to the app, or when an open sheet closes.
- MemoCtrl asks the server for a memo before it sends a change of it.
- When the two devices chose differently who can see a memo, the stricter choice counts. An open memo shows it when the server's choice changes.
- A file added on the other device stays with the memo (found by reading, not tried on a phone).

If MemoCtrl is closed at the very moment a new memo is being saved and the server's answer is lost, that memo can still be there twice. Its text isn't lost.

Turning on "Unlock with fingerprint" asks for your PIN first now, so that nobody else can add a finger as a way in. Tried with a stand-in reader; a real finger was not tried.

The page that asks for your PIN in Settings has a back button now, and leaving it while the PIN is being checked turns nothing on or off afterwards.

Tried on a phone against a stand-in server, also as an update from 1.0.22 with a change still waiting to be sent; not with a real Memos server.

## v1.0.22 (2026-12-26)

Text you're writing isn't lost any more when the memo is deleted on another device meanwhile. MemoCtrl keeps it as a new memo and says so. Tried on a phone with autosave on and off, and with the app lock coming on in the middle of it. The last words are also saved when the window closes right after them.

A memo that is missing from the server's list is now asked for by itself before its copy on the phone goes, and it only goes when Memos itself answers that it doesn't exist. An empty list, or a page of a Wi-Fi network or a proxy in between, no longer removes anything. Deleting a memo also only counts when the answer comes from Memos: tried with a sign-in page in between, where the cloud turned red and the memo was deleted on the server as soon as Memos answered again.

A photo you added that isn't uploaded yet keeps its memo on the phone, and goes along when a second copy of the memo is made (a test in the code).

If the phone's keyring doesn't answer while you sign out, MemoCtrl says that the sign-in is still kept there, and removes it at a later start.

Tried against a stand-in server; not with a real Memos server.

## v1.0.21 (2026-12-25)

Memos kept while this phone's keyring doesn't answer are an ordinary file until the keyring answers; they are now encrypted as soon as it does, instead of at the next start. When a server or proxy redirects a change in a way that drops it, MemoCtrl now says that it wasn't carried out; it could count as saved, going by the code. The keys of the PIN page stay in place while its text changes; at large text, taps could miss. New: short vibrations on tabs, switches and PIN keys, and a firmer one for a wrong PIN, in the same places as on Android. They follow the phone's own feedback setting. Holding a memo gives the firm one too. Fingerprint not tried.

## v1.0.20 (2026-12-25)

A new memo or an attached file whose answer from the server gets lost on the way is no longer sent twice: MemoCtrl gives each one its own number, and the server keeps it only once. That needs Memos 0.25.3 or newer; a server up to 0.25.2 can still get one extra copy after a lost answer. Memos that 1.0.19 or older sent without getting an answer can also appear twice, once, after this update: sync in 1.0.19 before updating to avoid that. A damaged file on this phone (memos, drafts, settings, accounts) is kept and you are told once, instead of the app starting over without a word. Signing out says so when it couldn't be saved, and then nothing is deleted. An address you were typing on the sign-in page stays when the app locks. **Security:** when the app lock's own file is damaged or gone, MemoCtrl stays locked with your PIN, or waits for the phone's keyring; turning the lock off or changing the PIN needs the keyring to answer.

## v1.0.19 (2026-12-25)

A new memo is no longer stored twice when the server's answer gets lost on the way: MemoCtrl first looks whether the memo already arrived. Two equal memos you make on purpose stay two. A voice memo that is playing stops when the app locks; behind another app it plays on.

## v1.0.18 (2026-12-24)

Security: while MemoCtrl is locked, open menus and windows are hidden too. The window for a saved view stays open while your server checks it; after a slow answer it no longer responded.

## v1.0.17 (2026-12-24)

The x on an attachment in the editor removes it again; it opened the file instead. A new memo has the cursor in it once its page is there, so you can type straight away; sometimes it wasn't. With the app lock on, opening the menu of a text field no longer locks the app. Text fields have a name for screen readers.

## v1.0.16 (2026-12-24)

"Add a reaction" and "Link a memo" open at their full height: before, only the first row of reactions was in sight.

## v1.0.15 (2026-12-24)

When the phone's keyring doesn't answer at the start, MemoCtrl no longer shows "No memos yet": it says your memos can't be opened right now and that nothing is lost, and goes on by itself as soon as the keyring answers. A PIN that couldn't be checked isn't called wrong and doesn't count as a wrong try, and the app says so when the key behind the PIN is gone. A wait after wrong PINs goes on while the app is closed and doesn't begin again once it is over.

## v1.0.14 (2026-12-23)

Works with Memos 0.25, 0.26 and the newest 26.10 and 26.11 servers too; comments no longer show up as separate notes; signing out tells you when the server still accepts the old sign-in.

## v1.0.13 (2026-12-23)

The app lock's settings now say correctly that your phone checks the fingerprint.

## v1.0.12 (2026-12-23)

"Forgot PIN?" now asks twice, deletes the sign-ins, memos, pictures and drafts on this phone first and takes the lock off last. If the app is stopped halfway, the reset is finished at the next start, before anything is shown. Memos that are only on this phone are deleted too, and the app says so first.

## v1.0.11 (2026-12-22)

**New:** with NtfyCtrl installed and switched on, background sync no longer keeps MemoCtrl in memory: NtfyCtrl starts it for each sync and it ends again. With the app lock on, MemoCtrl keeps its own timer.

## v1.0.10 (2026-12-22)

Messages about a failed connection or a file that cannot be read or written no longer show the system's own text such as "Connection refused (os error 111)": they say what happened in plain words, in English, Dutch, French and German.

## v1.0.9 (2026-12-22)

Security: the library that reads and writes ZIP exports was updated (three fixes); exports made by earlier versions still import. Battery: the memo list no longer refreshes every minute while MemoCtrl is in the background. Tapping the tab you are on scrolls back to the top. Messages sit above the tab bar and the New memo button and show their whole text. A crash on Places is fixed.

## v1.0.8 (2026-12-16)

The memos kept on the phone are now encrypted, so other programs can't read them. The app lock is harder to get around: the PIN is also tied to a secret in the phone's keyring, the lock stays on when its settings file is removed and the app locks when the phone's screen locks. PINs of 10 to 12 digits fit on the lock screen. A new server over plain HTTP is only accepted on a home or private address.

## v1.0.7 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.6 (2026-12-15)

The floating tab bar sits lower: 12 px above the bottom edge instead of higher up, with lists, mini player, buttons and toasts moved along.

## v1.0.5 (2026-12-15)

Fixes from a security review and testing on a real phone: the app lock checks one PIN at a time (also for Enter on a keyboard), plus app-specific fixes listed in the commits.

## v1.0.4 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.3 (2026-12-14)

Screens line up with the Android app: content and top bars 20 px from both edges, no doubled top bar padding.

## v1.0.2 (2026-12-14)

The Ctrl Tonal look of the Android app 0.15: colours from one tone (colour from the system accent by default), floating tab bar, Tags ring, new cards, profile tile and top bars, new app icon, system fonts.

## v1.0.1 (2026-12-14)

Separate test instance support (MEMOCTRL_TEST=1); no user-facing changes.

## v1.0.0 (2026-12-13)

First release.
