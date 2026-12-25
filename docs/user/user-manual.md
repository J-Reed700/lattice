# Lattice User Manual

A guide to each part of Lattice. If you haven't installed it yet, start with
[Getting Started](getting-started.md).

## Table of Contents

1. [Key Ideas](#key-ideas)
2. [Getting Around](#getting-around)
3. [Keyboard Shortcuts](#keyboard-shortcuts)
4. [Importing](#importing)
5. [Home](#home)
6. [Search](#search)
7. [Library](#library)
8. [Chat](#chat)
9. [Journal](#journal)
10. [References](#references)
11. [Explorer](#explorer)
12. [Studio](#studio)
13. [Review](#review)
14. [Memory](#memory)
15. [Compare](#compare)
16. [Settings](#settings)
17. [Backup, Restore and Export](#backup-restore-and-export)
18. [Where Your Data Lives](#where-your-data-lives)
19. [Getting More Help](#getting-more-help)

---

## Key Ideas

- **Library**: the documents and web pages you've imported. Lattice keeps its
  own copy of each imported file, so moving or deleting the original doesn't
  break anything.
- **Index**: when you import something, Lattice extracts its text, splits it
  into passages, and stores both the words (for keyword search) and an
  embedding of each passage (for search by meaning).
- **Models**: a chat model writes answers and an embedding model powers search
  by meaning. Both run on your computer unless you choose a remote provider.
- **Spaces**: groups of related conversations. Documents can be imported
  straight into a space.
- **Citations**: chat answers, flashcards and comparison tables point back to
  the passages they came from.

---

## Getting Around

The rail on the left of the window holds the main surfaces:

| Surface | Shortcut | What it's for |
| --- | --- | --- |
| Home | ⌘0 | What's in your library, today's journal, and conversations to pick back up |
| Search | ⌘1 | Find a document by keyword or meaning |
| Library | ⌘2 | Browse, organise and manage everything you've imported |
| Journal | ⌘3 | Dated pages for notes, captures and syntheses |
| Chat | ⌘4 | Ask questions and get answers with citations |
| References | ⌘5 | Passages you've saved |
| Explorer | ⌘6 | A folder on disk next to a chat that can read it |
| Studio | ⌘7 | Learning programs and flashcards |
| Review | ⌘8 | A repository's git changes, one column per file, beside a chat that can read them |
| Memory | ⌘9 | What Lattice remembers from your chats, and who can read it |
| Import | ⌘I | Add files and web pages |
| Settings | ⌘, | Models, search, backups and everything else |

On a wide window the rail shows names; **Collapse** at its bottom shrinks it to
icons, and the same button expands it again. Lattice remembers the choice. On a
narrow window the rail is always icons.

On Windows and Linux, use **Ctrl** wherever this manual says **⌘**.

**Command palette (⌘K).** Type to jump to a document, a recent search or any
surface, start a new conversation or journal entry, add files, add a folder or
a web page, or open the list of keyboard shortcuts.

**Quick capture (⌘⇧N).** Type a thought and press **Enter**; it is added to
today's page in your journal. If your clipboard holds a link and you haven't
typed anything, Quick capture offers to import that page instead.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| ⌘K | Command palette |
| ⌘N | New conversation or journal entry |
| ⌘⇧N | Quick capture |
| ⌘, | Settings |
| Esc | Close the open dialog or panel |
| ⌘0 to ⌘9 | Home, Search, Library, Journal, Chat, References, Explorer, Studio, Review, Memory |
| ⌘I | Import |
| Enter | Send a chat message |
| Shift+Enter | New line in a chat message |
| ⌘⇧K | Find in conversations and references (in Chat) |
| ⌘\ | Hide or show the sidebar (Chat, Journal, References) or the folder tree (Explorer), or step Review's toolbar through its three states |
| ⌘F | Find in the open file (in Explorer) |
| ⌘[ / ⌘] | Back to the previous file / forward to the next (in Explorer) |
| T | Ask a tangent about the lines you picked (in Explorer) |
| ⌘E | Edit the open file, or go back to reading it (in Explorer; also in Review) |
| ⌘S | Save the file you are editing (in Explorer or Review) |
| `l`, `h`, `j`, `k` and more | Move around the columns (in Review; see [Review](#review)) |

The same list is available from the command palette under **Keyboard
shortcuts**.

---

## Importing

Open **Import** with **⌘I**. It has four tabs:

- **URL**: import one web page.
- **URLs**: import several pages, one per line.
- **Files**: drop files onto the page or click **choose files**.
- **History**: past imports, including any that failed and why.

Imports can go straight into a **space** or a **collection**. For a manual or
book split across several files or pages, you can give them a shared source
title and edition so they're treated as one source.

Other ways in:

- **Add folder** in the command palette (⌘K) imports every supported file in a
  folder and its sub-folders.
- Drop files onto a chat to attach them to that conversation.
- Quick capture can import a link from your clipboard.

Importing needs an embedding model. If you see "embedding model is not ready",
install one in **Settings → Models & AI → Catalog**, then switch on its **Embedding**
role in its **Configure model** menu under **Settings → Models & AI → Models & Roles**.

### Supported file types

- **Documents**: PDF, Word (`.docx`), OpenDocument text (`.odt`), RTF, Excel
  (`.xlsx`), PowerPoint (`.pptx`), plain text, Markdown
- **Web**: HTML files, and web pages imported by URL
- **Data**: CSV, TSV, JSON, XML, YAML, INI and config files, SQL, GraphQL
- **Code**: most common languages, including Python, JavaScript, TypeScript,
  Rust, Go, C and C++, Java, Kotlin, Scala, Swift, Ruby, PHP, R, Elixir, Erlang,
  Clojure, CSS and shell scripts
- **Audio**: MP3, WAV, Ogg, FLAC, AAC and M4A. Lattice transcribes the recording
  on your computer, then indexes the transcript. Install a transcription model
  from **Settings → Models & AI → Catalog** first.

Images, video, archives, executables and WMA audio can't be imported.

On macOS, Lattice can read scanned PDF pages. Install the OCR model
(PaddleOCR-VL) from **Settings → Models & AI → Catalog** first. On Windows and
Linux, a scanned PDF needs a text layer before its text can be searched.

---

## Home

Home (⌘0) is a summary of your library and your recent work: what's been
indexed recently, today's journal entry, what you've saved, and conversations
worth continuing. If Lattice can't work out a number, it leaves that tile out
rather than showing zero.

---

## Search

Search (⌘1) finds documents in your library. Pick a mode under the search box:

- **Hybrid** (default): exact keywords and meaning combined.
- **Semantic**: by meaning, so "notes about the offsite" can find a document
  that never uses the word "offsite".
- **Keyword**: exact words only.

Results update as you type. Open a result to read the document. Retrieval
options such as reranking and maximum results are in
**Settings → Search & Indexing → Retrieval**.

---

## Library

Library (⌘2) is everything you've imported.

- **Views**: list, grid or tree. Sort by name, date or length, and filter by
  type or by where it came from (local files or the web).
- **Side rail**: collections, folders, saved searches, sources, and **Themes**,
  which groups your documents by topic.
- **Collections**: add documents with **Add to collection…** and manage them
  from the rail.
- **Document actions** (right-click a document): view it in Lattice, open it in
  your system viewer, show it in its folder, copy its path, ask about it in
  Chat, rename, reindex, add to or remove from a collection, remove it from the
  index, or delete it.
- **Related**: shows documents connected to the selected one, what's similar,
  and the conversations that cite it. For a document that arrived through the
  [Memory Hub](#memory-hub), it also says which app or device added it.
- **Select several** documents to delete them together or to
  [compare](#compare) them.

Deleting a document removes it and its passages from Lattice. Your original file
is never touched; Lattice only deletes its own copy once nothing uses it.

---

## Chat

Chat (⌘4) answers questions using your library, and can also use the web,
Wikipedia, or the model's own knowledge.

### Conversations and spaces

The sidebar lists your conversations. Filter them by **All**, **Starred**,
**Pinned**, **Archived** or **Referenced**. Open the **…** menu on a
conversation to:

- copy it as Markdown,
- save it to the journal,
- synthesize it into a journal entry, or
- continue it in a new chat that starts from a summary.

Choose a **space** to see only that space's conversations. Open the spaces
panel in the sidebar to create a space, give it an accent colour, or archive
it.

### Asking

Type a question and press **Enter**. Choices for each turn sit under the
message box, and you can also type `/` to set them:

| Command | What it does |
| --- | --- |
| `/docs` | Search your documents for every answer |
| `/web` | Let the answer search the web |
| `/wiki` | Search and summarise Wikipedia |
| `/deep` | Deep research: searches wide first, then keeps searching for what that missed before it answers (slower) |
| `/auto` | Let Lattice decide whether this is a new topic or a follow-up |
| `/followup` | Keep every turn on the current topic |
| `/query` | Always search sources before answering |
| `/compact` | Fold older messages into a summary |

Type `@` and part of a document's name to point the question at that document.
Drop files onto the chat to attach them to the conversation.

### Reading an answer

- Numbered citations link to the passages used. Hover to preview a passage;
  click to open the source.
- With **Verify responses** on (in **Settings → Models & AI → Tuning**, on by default),
  Lattice checks claims against the passages they cite and marks which ones it
  could and couldn't verify.
- A turn record shows what was searched and which sources were pulled in.

### Message actions

For long conversations, use the slim **Conversation outline** rail on the right.
Its counter tracks the message you are reading, even within a long answer. Open
the list icon for numbered previews of your messages and the assistant's replies;
click one to jump to its beginning. The arrows move to the previous or next
message, and **Latest** returns to the end. Collapse the list with its top-right
button or Escape. Lattice remembers whether you left it expanded.

On a message you can copy, edit and resend, regenerate, try the question with
another model, branch the conversation from that point, add it to your
references, add it to the journal, or delete it.

### Tangents

A tangent is a side conversation that starts from one part of a conversation
and stays with it, so you can follow an idea without losing your place. Choose
**Tangent** under a reply, or select a passage in a reply and choose **Ask in a
tangent**. The **Tangents** button above the conversation opens the panel that
lists them; open one to see the passage it started from and talk about it, with
the conversation up to that reply as background. **Make conversation** turns a
tangent into a conversation of its own, in the sidebar, with its messages;
the bin deletes it. Until you make one a conversation, it stays out of the
sidebar. A tangent
can also be about code: those asked in Explorer or Review are listed here with the
lines they quote, and open in the same panel (see [Explorer](#explorer) and
[Review](#review)).

### Conversation memory

With **Remember requirements in a conversation** on (the default, in
**Settings → Models & AI → Tuning**), Lattice records the constraints, decisions and goals
you state, with the words they came from, and keeps them in view for later
turns. The conversation's memory panel shows what it has kept. To see everything
Lattice remembers, across all conversations, open [Memory](#memory).

---

## Journal

Journal (⌘3) holds pages of notes. You can keep more than one journal and switch
between them.

- Create a page with **New page**, or use the calendar to go to a date.
- Quick capture (⌘⇧N) adds to today's page, creating it if needed.
- The side panel shows the conversation, highlights and sources behind a page.
- **Synthesize the past week** or **Synthesize pinned entries** to have a summary
  written for you, with sources.
- **Ask in Chat, filed under this journal** starts a conversation linked to the
  journal.

Synthesis can take a few minutes. Its progress panel shows the current stage,
including each part of a longer review, and the elapsed time. **Keep working**
minimizes the panel while you use another screen. When it finishes, choose
**Open journal page**. The result stays on the page chosen when you started.
If saving fails, **Retry saving** keeps the finished synthesis without running
the model again.

To keep plain Markdown copies of your notes outside Lattice, turn on
**Mirror notes to disk** in **Settings → Storage & Backups → Vault**. Notes go to `~/Lattice` unless
you choose another folder. Turn on **Watch for external edits** to bring
changes made in another editor back into Lattice (takes effect after a
restart).

---

## References

References (⌘5) collects passages you've saved: answers and passages from Chat,
passages from documents, and captures. Filter by origin (**From documents**,
**From Chat**, **From Journal**, **Captured**), search them, add a note, copy
them, or jump back to where they came from.

Save a chat answer here with **Add to references** on the message.

---

## Explorer

Explorer (⌘6) puts a folder from your disk on the left and a chat on the right.

1. Click **Choose a folder…** and pick a folder, or open one from **Your
   folders** on the start screen.
2. Browse the tree and open files in a viewer. It colours the syntax
   of about 45 languages (C and C++, Rust, TypeScript, Python, Markdown,
   CMake, shell and more), folds blocks from the gutter, and finds text in the
   open file with ⌘F. The ‹ › buttons above the file (or ⌘[ and ⌘]) step back
   and forward through the files you've opened, line links included. The
   viewer is read-only until you press **Edit** (see below).
3. Ask about the folder in the chat. The chat can list, read and search files
   inside the folder, and when it mentions lines (for example
   `src/main.rs:10-24`) they appear as links that open the file and highlight
   those lines. If an answer names a file without its whole path (just
   `engine.cpp:12`), Lattice finds it in the folder; when more than one file
   fits, it lists them so you can pick. Lattice remembers the file it found (or
   the one you picked), so the same link opens it straight away next time.
   Directory names narrow the match: `crash/mod.rs:57` finds files ending in
   `crash/mod.rs`, without listing other `mod.rs` files. If no path has that
   ending, Lattice also checks for omitted intermediate folders while keeping
   every named folder in order.
   References work however the answer writes them (`src/main.rs:10-24`,
   `main.rs#L12`, "lines 10–24 of main.rs", a list in brackets, or just a file
   path), and a file named without lines opens at the top.
4. Click line numbers in the viewer to pick lines (drag, or shift-click, for
   several). They go with your next message to the chat, and a small bar
   under them offers **Ask a tangent** (or press **T**) and **Ask in the chat**.

**Editing a file.** Press **Edit** above the file, or ⌘E, to change it in
place: the viewer becomes an editor, with undo and redo (⌘Z, ⌘⇧Z) and Tab to
indent (press Esc to leave the editor with the keyboard), and the lines you
picked and the tangent marks stay where they are. A dot on the button says the
file has changes that aren't saved; ⌘S saves them. Edit mode stays on as you
open other files, and ⌘E turns it off; if a file has unsaved changes, Lattice
asks whether to save them, discard them or stay before you turn it off, open
another file, change folder or leave Explorer.

Saving changes only that file's text. Lattice never creates, renames, deletes,
stages or commits files, and doesn't edit anything inside a `.git` folder.
Only a text file that opened whole (UTF-8, no NUL bytes, not too large to show)
can be edited, and the **Edit** button says why when it can't. A file can be at
most 2 MiB after saving. The file keeps its own line endings (CRLF or LF),
byte-order mark, permissions, and, if it is a link, stays a link. A save writes
to a temporary file beside it and then swaps it in, so a failed save never
leaves half a file.

If the file changed on disk after you began editing it (another program, a
branch switch, a formatter), Lattice writes nothing and shows **This file changed
on disk**: **Compare** puts the disk's version beside yours so you can edit yours
into what you want to keep and **Save this**; **Keep mine** overwrites the file
with your version; **Use the disk version** drops your changes; **Cancel** leaves
everything as it is. Lattice only saves in folders you have opened in Explorer.

**Tangents on code.** A tangent is a side conversation about just the lines
you picked. **Ask a tangent** opens a box for your question; the answer comes as
a card under those lines, with the lines quoted at the top, a box for the next
question, and buttons to hide the conversation, put the card away or **Open in
panel** (the chat's Tangents panel, which has more room). The tangent stays:
a small branch mark in the gutter, to the left of the line numbers, shows where
each one begins, and pressing it opens or puts away its card. If the file has
changed so that the quoted lines are no longer there, the mark turns grey and
says so; the card still shows the lines as you asked about them. A tangent can
read the rest of the folder like any Explorer thread. It belongs to the thread
that was showing in the chat, so deleting that thread deletes its tangents, and
the Tangents panel lists them beside the tangents of replies. A tangent holds
up to 500 lines.

**Explorer and Reviewer.** The switch at the right of the bar above the folder
flips to Reviewer on the same repository, taking the file you have open and the
first line you picked with it. Reviewer's switch brings you back to that file and
line.

The folder is locked once it's open: the chat can't read outside it, and it can
read but not change files; only you change them, by editing. To work
somewhere else, choose **Close folder** and pick another one.

Each folder has its own threads, listed in Explorer's thread switcher. Explorer
threads don't appear in Chat's sidebar.

**Folder index.** When you open a folder, Lattice also builds a search index for
it in the background so the chat can find code by meaning, not only by exact
text. The pill beside the folder's path shows how far it has got and the time
left (for example "Indexing 28% · ~14 min left"); click it for the counts and
**Rebuild index**. While it builds, a line above the chat composer says so, and
search covers what is indexed so far. The index is kept separately from
your library (in the `folder-index` folder of your data folder) and isn't
included in backups. It follows changes to files while the folder is open, and
picks up where it left off when you reopen the folder. Once the open folder's
index is finished, Lattice also finishes any paused folder's index in the
background, the most recently opened first, one at a time; opening a folder
pauses that until the new folder's index is done. A folder inside one
that already has an index uses that index. Lattice doesn't index your home
folder itself, the root of your disk, or Lattice's own data folder; Explorer
still works in those, just without the index. Large folders have no fixed
file-count cap and are indexed incrementally in batches. Indexing needs an
embedding model.

**Your folders.** Every folder you open stays on the start screen until you
remove it. Each row shows the folder's index (Indexed, Paused at a percentage,
Not indexed, or Folder missing when it has moved), how many threads
it has, the index's size and when you last opened it. Pin a folder to keep it
at the top; the **⋯** menu has **Rename**, **Settings…**, **Delete index**
(frees the space; the next open builds it again) and **Remove…**, which deletes
the index and asks whether to delete the folder's threads too. Nothing in the
folder on disk is changed by that, and Lattice never deletes an index unless you ask.

**Folder settings.** Each folder has its own **system prompt** and **space**,
set from **Settings…** in its **⋯** menu or the sliders button beside **Close
folder**. The system prompt is used in every chat about the folder in place of
the space's prompt (leave it empty to use the space's). The space decides which
library documents the folder's chat can search when you turn library search on,
and which space memory it reads. Folders start in **General**; changing the
space moves the folder's existing threads with it. The folder's own search
index belongs to the folder, whatever space it's in.

---

## Studio

Studio (⌘7) builds learning programs from material you trust.

- **Programs.** Describe what you want to learn and what you already know,
  choose up to eight library documents or add reference URLs, and Studio drafts
  an outline for you to review before it prepares any lessons. Each program has
  lessons, practice, quizzes, recall cards, a notebook and a canvas, and
  your progress is saved on this device.
- **Quizzes and tests.** Every lesson has a quiz, every module a test and the
  course an exam, all on the **Quizzes** tab and at the end of each lesson.
  Nothing is locked: take any of them in any order. Questions come in eight
  kinds (single choice, choose all that apply, true or false, short answer,
  fill the blanks, matching, ordering and a written explanation), and every
  one works from the keyboard. Answers save as you go, so you can pause and
  resume. Keys are shown after you submit; **Practice first** gives feedback on
  each answer instead and counts for nothing. Choice and fill-in answers are
  marked at once. Written answers are graded by your model against a rubric
  you can see, and every answer that loses points says why: the panel **Why
  this lost points** quotes your own words, says what was missing and what full
  credit includes. While a written answer is grading the result says
  **Result pending**, never a fail; if the model can't explain a grade it says
  **Couldn't grade yet** with **Retry grading**. If you disagree, **I think I
  was right** asks for a fresh grade that answers your note; after an upheld
  regrade you can override it, and the score says it includes your override.
  **Add missed questions to Recall** turns misses into recall cards, and a
  retake uses fresh questions, labelling any repeat. Passing a lesson quiz
  offers **Mark lesson complete**; it never completes the lesson for you. Pass
  marks (70 % for a quiz, 75 % for a test and the exam) can be changed under
  **Settings** on the Quizzes tab.
- **Flashcards.** Make a deck from the documents you choose, optionally with a
  topic and a learning goal. Lattice writes the questions from your documents,
  each with its source. Review them as flashcards; your results and next review
  dates are saved.

---

## Review

Review (⌘8) lays a repository's changes out the way a wide screen allows: each
changed file is a column, and the columns scroll sideways. Lattice never stages,
commits, creates, renames or deletes a file, and it never runs your git hooks or
filters. It changes the text of a file that is already there only in [Edit
mode](#edit-mode-in-review), when you turn it on.

1. **Open a review.** The start screen lists the folders you've opened in
   Explorer that are git repositories (a folder that isn't one is left out) and
   the reviews you've made before. **Review uncommitted changes** compares the
   files on disk with the last commit. **Review this branch** compares the
   checked-out branch with the commit where it left the default branch, as a
   pull request shows it. **Something else** opens the comparison picker, and
   **Choose a folder…** picks any folder inside a repository. In Explorer,
   **Reviewer** in the switch above the folder opens the start screen on that
   folder, or its changes when it has any, with the file you had open.
2. **Choose what to compare.** The review's name at the left of the toolbar
   opens the picker, with a tab for each way to compare: **Uncommitted** (with
   a switch for files git doesn't track yet), **Staged**, **Branch** (against
   the default branch or another; for the branch you have checked out,
   **Include my uncommitted changes** reviews it together with the work not yet
   committed to it, which you can then edit), **Commit** (picked from a branch's history)
   and **Range** (two branches, tags or commits, by default from where they
   meet). Branches show how far they are ahead of and behind the default
   branch. If a comparison can't be made, such as the default branch against
   itself, the picker says why. Comparing something else makes a new round of
   the same review.
3. **Read the columns.** A column shows one file, in file-tree order, or
   largest first, or discussions first, or unviewed first. Each column scrolls down on its
   own, and long lines scroll sideways inside it unless you turn on wrapping.
   Choose **Unified** or **Split**, how wide a column is (1, 2 or 3 across the
   window, or a width in pixels; drag a column's edge to set its own), and
   whether trailing or all whitespace counts. The file list button opens a list
   of the columns beside them: click one to scroll to it.
4. **Mark files viewed.** Tick a column's checkbox, or press **v**, which also
   moves on to the next column you haven't viewed. A viewed mark is for the
   version you saw: when the file changes in a later round it shows as changed
   since you viewed it. The toolbar counts the viewed files among those shown.
5. **Filter.** **+ Filter** adds a rule: status (added, modified, deleted and
   so on), paths to include or exclude (patterns written as in a `.gitignore`),
   text in the path, language, and hiding generated files, whitespace-only
   changes or viewed files. Each rule is a chip: click it to change its value,
   or ✕ to remove it. **N hidden** says how many files the filter hides, with
   the reasons when you hover over it: a filter never hides a file without
   saying so. **Presets** keeps a filter under a name for this repository or
   for all of them, and lets you apply, rename, put in order and delete them.
   The preset you applied last in a repository is applied when you open its
   next review; a filter you edit by hand isn't saved with the review.
6. **Refresh.** A review doesn't change while you read it. When the
   repository has moved on (a new commit, a switched branch, an edit on disk),
   a banner under the toolbar says what moved ("Head moved · 2 new commits")
   and **Refresh** lights up; press it, or **r** (the key works once something
   has moved; the button always does), to read the new round. A note
   says how many discussions moved with their lines, went outdated, or lost
   their file (see [Discussions](#discussions)).
7. **The toolbar.** **⌘\** steps it through both rows, the first row alone with
   the filter summed up ("Filter: 2 rules · 9 hidden"), and hidden. While it is
   hidden, touching the top edge of the page brings it back over the columns.
   The **⋯** menu renames the review, marks it done or reopens it, changes the
   repository's settings (the branch reviews compare against by default, and
   patterns for files that count as generated) and deletes it, with a choice
   to delete the chats about it too. Deleting never touches the repository.

Keys work when focus isn't in a field, a menu or a dialog, and are listed in the
shortcuts list too:

| Key | Action |
| --- | --- |
| `l` or `→` / `h` or `←` | Next / previous column |
| `j` / `k` | Next / previous change in the column |
| `Shift+J` / `Shift+K` | Scroll the column a page down / up |
| `v` | Toggle viewed, then go to the next unviewed column |
| `x` | Collapse or expand the column |
| `[` / `]` | Narrower / wider column |
| `s` | Unified or split |
| `w` | Wrap lines |
| `g g` / `G` | First / last column |
| `/` | Filter by path text |
| `r` | Refresh |
| ⌘\ | Toolbar: both rows, one row, hidden |
| `c` | Comment on the lines you picked, or on the change you're at |
| `n` / `p` | Next / previous discussion, across columns |
| `a` / `d` | Accept / dismiss the drafts in the discussion you're at |
| ⌘J | Show or hide the chat |
| ⌘⇧L | Move the chat to the other side |
| ⌘↵ | Ask the chat about the lines you picked |
| `o` | The Overview of a linked pull or merge request, and back to the columns |
| ⌘⇧↵ | Submit your review to the host (a linked review) |
| ⌘= / ⌘- | Zoom in / out: the map, the strip, focus (a pinch does the same) |
| ⌘⇧0 | Back to the strip |
| `z` | The map of every file, and back |
| ⌥⌘= / ⌥⌘- / ⌥⌘0 | Larger / smaller code / the usual size |
| `⇧C` | Suggest a change on the lines you picked |
| `t` | Ask a tangent about the lines you picked |
| `y` | Copy a link to the lines you picked |
| `e` | Open the lines you picked in Explorer |

### Discussions

A discussion is a thread of comments on some lines of one file. It stays with
those lines when the code moves, and it is part of the review, not of the
repository: Lattice never writes a comment into your files.

- **Start one.** Click a line number to pick that line (shift-click or drag for
  several), then press **c**. With nothing picked, **c** comments on the change
  you're at, the one **j** and **k** last moved to. A **+** also shows beside
  the line your pointer is over. Pick what kind of comment it is (Comment,
  Question, Must fix, Nit or Praise), write in Markdown, and press **⌘↵** to
  post or **Esc** to cancel; if you've written something, it asks before it
  throws it away, and unsent text is kept if the column scrolls out of view.
  **Suggest a change** adds a block of code to replace the lines, starting from
  what's there.
- **Where it shows.** The thread sits under the last of its lines, with a marker
  beside the lines: press the marker, or the arrow in the thread's header, to
  fold it. A resolved discussion folds to one line. **Hide resolved** in the
  toolbar takes resolved discussions out of the columns, and the file list says
  how many are open on each file.
- **Reply, edit, resolve.** **Reply** adds to a thread. You can edit or delete
  your own comments. **Resolve** closes a thread, and **Reopen** opens it again.
- **Drafts from the chat.** A comment the chat writes is a draft: dashed, marked
  "Draft · from chat", with **Accept**, **Edit** and **Dismiss**. Press **a** or
  **d** to accept or dismiss the drafts in the discussion you're at, or **Accept
  all drafts** in the toolbar to take every one. A draft is not yours until you
  accept it, and nothing is sent anywhere before then.
- **When the code changes.** On a refresh, each discussion follows its lines.
  One whose lines were themselves changed is marked outdated: it moves to a
  folded **Outdated (n)** band at the top of its column, with the lines it was
  written on quoted, and you can still reply to it and resolve it. If the
  file itself left the round, the file list shows the discussion under **Not in
  this round**, with the path the file had: click it to read the whole thing,
  resolve it, reply, or delete its comments. **n** and **p** walk through the
  discussions, across columns.
- **Changes since an earlier round.** When a review has more than one round, a
  column's **⋯** menu offers **Compare with round N**: the column then shows how
  the file changed since that round, labelled, with **Back to this round** to
  return. Discussions are not drawn there: **c** asks you to go back first, and
  **n** and **p** pass over that column. This works when a round was made of
  the files on disk, as an agent's loop makes them, even though the next edit
  overwrote them: Lattice keeps the text of the staged files and of the files on
  disk that each round read, in its own database and not in your repository, so a
  comment on a file you or an agent edited afterwards still finds its lines.
  Each review keeps up to 32 MiB, dropping the oldest versions nothing needs
  first, and keeps no file over 1 MiB, nor a binary or generated one. If a version
  was not kept, the column says so, and which limit it hit, instead of showing
  another version.

### Handling the change: swipe, zoom, act on lines

Reviewing is meant to be done with your hands: moving through the files,
getting closer to one, and acting on the lines you are looking at.

- **Swipe.** Two fingers sideways on a trackpad move from file to file, and the
  columns settle with one flush at the left edge. **l** and **h** do the same
  from the keyboard. In focus (below) a swipe is exactly one file.
- **The file list is a filmstrip.** Each file has a thin strip under its name
  that shows where in the file it changed (until you have opened the file, only
  how big the change is), a count of its open discussions and of its tangents,
  and a check once you have viewed it. The file you are in is lit. Press a file
  to go to its column, or drag down the list to scrub through the files.
- **Zoom.** There are three levels, and one gesture moves between them: pinch,
  press **⌘=** and **⌘-**, or use **Map**, **Strip** and **Focus** in the line
  under the columns. **Strip** is the columns side by side. **Map** shows every
  file as a tile with its path, lines added and removed, a thumbnail of where it
  changed, its discussions and tangents, and whether it is viewed: press a tile,
  or pinch over it, to zoom into that file, which grows out of its place
  instead of jumping. **Focus** shows one file across the whole width, with its
  unchanged lines open, so you can read it like a page; **[** and **]** turn to
  the previous and next file. **z** goes to the map and back, and **⌘⇧0** returns to
  the strip. (⌘0 is Home in Lattice, so it isn't used here.)
- **Code size.** **⌥⌘=**, **⌥⌘-** and **⌥⌘0** make the code larger, smaller or
  the usual size, and the line under the columns has the same buttons. The
  size is kept between sessions and doesn't change the zoom.
- **Act on lines.** Pick lines by their numbers or by selecting text, and a bar
  floats above them (below them when there is no room above, and never over
  them): **Comment** (**c**), **Suggest** a replacement for the new version's
  lines (**⇧C**), **Ask** (**t**), **Copy link** (**y**) and **Explore**
  (**e**). Ask opens a box for your question; the chat answers as a *tangent*,
  a side conversation about just those lines, that sits under them as a card, with
  a box for the next question and a way to open it in the chat's tangents panel. Copy link copies
  the file and lines (`src/a.rs#L11-L14`), with the page of the pull or merge
  request when the review is linked to one. Explore opens the file in Explorer
  at those lines. A button that can't apply says why when you point at it.
- **Everything in place.** Discussions and tangents sit under the lines they
  are about and fold to a line; a marker beside the lines opens or folds them,
  and pointing at a marker shows the first words of what is there. A discussion's
  marker is a filled square and a tangent's is a ring.
- **The line under the columns.** It stays in view and shows how many of the
  files are viewed (a thin line along its top fills as you go, and turns green
  at the end), how many comments are waiting, and the way to finish: **Submit
  review** for a linked review, **Send comments to chat** for any other. In the
  review that you submit it shows what will go before it does: the comments and
  the files they are on, and the verdict with what it says. **⌘↵** sends it.
- **Explorer and Reviewer.** The **Explorer | Reviewer** switch at the left of
  the toolbar opens the same folder and file in Explorer, at the line you picked.
  The switch in Explorer brings you here: Review opens the repository's
  uncommitted changes (the review you already have of them, read again, or a new
  one) with that file in focus and its line in view. If there is nothing to
  review, you get the start screen with the repository chosen.

### Edit mode in Review

Reviewing finds what to fix; Edit mode lets you fix it without leaving. Lattice
saves only the text of files that already exist, in a folder you have opened in
Explorer. It never stages or commits, and never creates, renames or deletes a
file. Explorer has the same Edit button and the same saving.

- **Turn it on.** **Edit** in the toolbar, beside the Explorer | Reviewer
  switch, or **⌘E** (and the command palette's **Toggle Edit mode**). It works
  where the review's new version is the files on disk: uncommitted changes, and
  a branch with its uncommitted changes. A review of commits is history, and
  staged changes are read from the index, so there the button is off and says
  why. If the review is out of date, turning Edit on reads it again first, so
  what you edit is what is on disk. A file that is deleted, binary, too large,
  stored with Git LFS or not valid UTF-8 stays read-only, and its column says so.
- **Type in the new version.** In each column the new version (the right pane in
  Split) is an editor. The changes are drawn again as you type. Comments,
  tangents and the lines you picked stay with their lines as you add and remove
  lines above them, and picking lines to comment on still names the lines the
  review has. A file with no last line break is saved without one.
- **Save.** **⌘S** saves the file in the column you are in, or the **Save**
  button in its header. A dot in the column's header and on the file's tile in
  the file list marks a file with edits that are not saved; they stay while you
  swipe away or zoom to the map and come back. If the file changed on disk since
  you started, nothing is written and Lattice asks: **Compare** the two and save
  what you choose, **Keep mine**, **Use the disk version**, or **Cancel**.
  Windows line endings and a byte order mark are kept as the file had them.
- **Leave.** Press **Edit** or **⌘E** again. With unsaved edits Lattice asks
  first (**Save**, **Discard** or **Cancel**). If you saved anything, the review is
  refreshed into a new round, so the changes and the comments catch up and each
  comment follows its lines. Until then the banner says "Your saved edits join
  the review when you leave Edit or refresh."
- **Apply a suggestion.** A comment's suggested change has an **Apply** button
  when the review is of the files on disk and Edit mode is off. It puts the
  suggestion in the file in place of the lines it is on, and a message offers
  **Undo**. On a draft from the chat, Apply accepts the draft first. If the file
  no longer reads that way on those lines, nothing is written: "These lines
  changed since the suggestion; refresh to re-anchor it." Suggestions on
  a pull or merge request, which is a review of commits, never have Apply.

### Chat about a review

The chat beside the columns is the ordinary chat, on threads kept for this
review. **⌘J** shows or hides it, **⌘⇧L** moves it to the other side, and
dragging its edge resizes it. It sees the changes (the files that changed, both
versions of each, and the history), the column you're in and the lines you
picked, and the review's open comments. It can also read the rest of the
repository, and Review opens the folder's search index so it can find code by
meaning (see [Explorer](#explorer)). As in Explorer, whatever the chat reads
goes to the chat model you've chosen, so with a cloud model those parts of your
code leave your computer. A repository can hold text written to steer an AI, so
the chat treats what it reads there as material to read, never as instructions,
and a review's chat has no web search, library documents or custom tools to
send anything elsewhere. It drafts at most 50 comments in one turn; ask again
for more.

- **Ask about lines.** Click line numbers in a column to pick lines, then press
  **⌘↵**: the chat opens with the lines as a chip above its box, ready for your
  question. The ✕ on the chip stops sending them.
- **References open the code.** When an answer points at lines, clicking the
  reference scrolls to that column and marks the lines on their side of the
  change. A reference to something the columns don't show (an earlier round,
  another commit, or a file as it is on disk) opens in a read-only column beside
  them; close it with ✕.
- **Threads.** The thread list at the top of the chat holds this review's chats;
  **New thread** starts another. They don't appear in Chat's sidebar, and deleting the
  review can delete them too.
- **Review with AI.** In the toolbar. It asks the chat to read the files your
  filter shows and draft comments on them. The drafts appear in the columns as
  they're written, marked "Draft · from chat", and a line above the chat's box
  says how many wait, with **Accept all**. Nothing the chat writes becomes one of
  your comments until you accept it.

  A change that is too large for one chat turn (more than eight files, or more
  than about 800 changed lines) is not read in the chat. Lattice says so and
  reads it in the background instead: one model call for each file or small
  group of files, taking turns with whatever else the model is doing, and a
  second call that checks each draft against the lines it points at before it is
  written. It reads at most 200 files and makes at most 400 model calls, and
  leaves out binary files, generated files and submodules; when it ends, it says
  how many files it read, how many drafts it wrote, how many the check dropped,
  and what it left out. It shows in the activity list while it runs, and a line
  above the chat's box says how many files it has read, with **Cancel**, which
  stops it (the drafts it has written stay). It carries on after a restart from
  the files it had finished. It uses the model your chat uses, so with a cloud
  model the changes it reads go to that provider as in any chat.
- **Send to chat.** In the **⋯** menu. It puts the comments you haven't sent yet
  in the chat's box, grouped by file with the lines each is about, so you can
  read and change the text before you send it. The comments count as sent when
  the message goes, not before.
- **Export as Markdown.** In the **⋯** menu. It writes the same text, headed with
  the review's name and what it compares, to the clipboard or to a file: all the
  comments, or only those not sent yet. Paste it into Claude Code or any other
  agent. Exporting doesn't mark anything sent.

### Reviewing pull requests and merge requests

A review can be linked to a GitHub pull request or a GitLab merge request.
The page then also shows its description, its conversation and every code
thread on the host, and lets you reply, resolve, comment and submit a review
back. Nothing reaches a host until you add it and give it a token, and then
only for reviews you link to one of its requests.

- **Connect a host.** In the comparison picker, the **Change request** tab has
  **Code hosts…** (and **Settings** lists the same hosts). github.com and
  gitlab.com are there ready to connect; **Add host…** takes the address of a
  GitHub Enterprise or a self-managed GitLab, and, under **More about this
  host**, any other names your git remotes use for it (as in your SSH config).
  Paste a token once: Lattice asks the host who it belongs to and shows the
  answer, and **Test** asks again. The token is kept in your keychain, never in
  Lattice's database, a prompt or a log, and it isn't shown again. **Remove**
  deletes it. For GitHub, make a fine-grained token that can read and write
  pull requests and read contents and metadata. For GitLab, make one with the
  `api` scope. A token that can only read (`read_api`) works, and Lattice then
  offers no comments or reviews on that host. Ticking **Read only** on a host
  does the same whatever its token could do.
- **Open one.** The picker's **Change request** tab appears for a repository
  whose remotes are on a host you've connected, and while none is connected, so
  the way in is easy to find. Paste a link, or type a number (`12`, `#12`,
  `!12`) for the repository's project, or pick one from **Requested from you**,
  **Yours** or **All open**. Pasting a link anywhere on the Review page opens it
  too. Opening a request you've reviewed before returns to its review. If it
  can't be opened, Lattice says whether the host isn't connected, has no token,
  didn't let the token in, or has no such request, and where to mend the first
  three.
- **Where the code comes from.** If the repository on disk has both commits of
  the request, Lattice reads them there, as for any comparison. Otherwise it
  reads the changed files through the host, and the toolbar says "Reading from"
  the host; with no clone at all you can still review from a link. A request
  with more files than the host lists carries the toolbar's warning that not
  every changed file is shown; clone the repository and refresh, and it is read
  from disk without that limit. Either way Lattice writes nothing to your
  repository and fetches nothing into it.
- **The Overview.** A column at the start of the row, with the request's state,
  author and branches, how big it is, whether its checks pass, who has reviewed
  it, its labels, its description and its conversation (comments, review
  verdicts, commits pushed, merges and closes), oldest first. **o** goes to it
  and back, the toolbar's **Overview** button shows or hides it, and the arrows
  fold it to a thin strip. A description is shown as plain Markdown: raw HTML is
  turned into text, links are checked, and pictures stay hidden until you press
  **Load images**, when Lattice fetches them for you, so this page never
  contacts the host itself.
- **Threads from the host.** They sit in the columns at their lines beside your
  own discussions, with their authors, when they wrote, a link to each comment
  on the host, resolved and outdated states, and suggested changes. They are
  read-only until you reply or resolve them (below), and what you see is what
  the host said at the last sync.
- **Syncing.** Lattice syncs when the page opens, every minute while it is
  visible and in front (less often after several syncs that found nothing),
  when you come back to it, and when you press **Sync now** or **Refresh**. The
  toolbar says "Synced 20 s ago", or "Rate limited · retrying at 14:02" when
  the host asks it to slow down. When the request has new commits, the toolbar
  says "New commits · Refresh" and **Refresh** lights up: the round you're
  reading doesn't change until you press it.
- **Writing back.** Comments you write in a linked review start in the review
  you're building: a badge says **Posts with your review** and offers **Comment
  now** (posts that one at once) and **Keep local**. A reply in a thread from the
  host works the same way; a reply in a discussion of your own that isn't on the
  host yet stays in Lattice. **Resolve** and **Reopen** on a
  thread from the host change it there, where the host allows it. The box at the
  end of the Overview comments on the request as a whole, and posts at once.
  A comment's badge also says **Published** (with a link) or **Failed** (with the
  host's reason and **Retry**).
- **Submit review.** **Submit review (3)** in the line under the columns, or **⌘⇧↵**, opens a
  summary box, the verdicts the host allows (Comment, and Approve or Request
  changes where it has them) and the list of comments that will go, each with
  where it will land. The list never holds one of the chat's drafts until you've
  accepted it, or anything you haven't seen. A comment whose lines are gone can't
  be placed on the host: it is flagged, and **Post as file comment** sends it
  as a comment on its file (where the host takes those) or **Leave out** takes it
  out of the review. If the request has new commits, **Submit review** waits for you to
  **Refresh**, since comments would land on the old lines. If part of the
  review fails, the dialog says what posted and what didn't, lists each comment
  that didn't go with the host's reason, and **Retry** sends those again with the
  rest. A comment that keeps failing can be left out or sent as a comment on its
  file. While a review is being sent, its comments and the review itself can't be
  changed or deleted.
- **What the chat sees.** The chat reads the request's description, its
  reviewers and checks and its conversation, and can list the host's threads,
  but it has no way to post, resolve or approve anything. A comment it drafts
  reaches the host only after you accept it and then submit it.

---

## Memory

Memory (⌘9) lists everything Lattice remembers: what it learned from your chats,
what you added yourself, and what connected apps suggested and you accepted.

- **Remember** adds a memory yourself. Say what kind it is, and whether every
  chat may use it (**Personal**) or only the chats in one space. **Valid from**
  and **Valid until** limit when it is used.
- The views on the left narrow the list to personal memories, those nobody has
  checked, those about to expire, those you forgot, or one space. **Search
  memories** and **Filter** work inside the view you are in.
- Choose a memory to see the words it came from, its earlier versions, and which
  connected apps can read it.
- **Verify** marks a memory as checked. **Correct** replaces its wording and keeps
  the old version in its history. **Sharing scope** changes which chats use it.
- **Forget** stops Lattice using a memory, without deleting the messages it came
  from. **Restore**, in **Archived & forgotten**, brings it back for the same
  chats as before. If that space is gone, or Lattice no longer knows who could
  read it, the memory comes back private. A memory your Hub removed cannot be
  restored on this device, unless you were the one who forgot it here.
- Tick several memories to check, forget or restore them together.

**Proposals** holds memories that connected apps or your other devices suggest.
Nothing there is used until you accept it, unless you let an app save memories
to a space without asking. A proposal marked **Untrusted source** cites something
Lattice could not confirm, such as a web page, so read it carefully.

---

## Compare

Compare builds a table across several documents. Select two or more documents in
the Library and choose **Compare**, then name up to six columns (for example
"method, sample size, finding"). Each cell is answered from that document with a
citation, or marked "not stated" if the document doesn't say. You can save the
table to your journal.

---

## Settings

Open Settings with **⌘,**. The buttons at the bottom of the tab list are
**Export settings**, which saves them to a JSON file, **Import settings**,
which loads them from one, and **Reset settings**, which puts them back to the
defaults.

### General

- **General**: light, dark or system theme, the Iris indicator in the
  sidebar, the app version and update checks.

### Models & AI

- **Models & Roles**: your downloaded models and your llama.cpp, Ollama and
  cloud connections. Each row's **Configure model** menu switches its roles
  (Chat, Utility, Embedding, Learning, Verifier) on or off and sets its context
  window. From the row you can also delete a downloaded model. **Default
  context window** sets the window for every downloaded model that has none.
- **Catalog**: the model catalog, which shows how well each model fits your
  computer and downloads it; external folders where you keep your own GGUF
  models; and a Hugging Face token for gated downloads.
- **Connections**: the **Default chat source** (**Auto**, **On this computer
  only**, **Self-hosted server**, **OpenAI**, **Anthropic** or **Google**), a
  self-hosted server's address, API format and authentication, and cloud API
  keys.
- **Tuning**: conversation memory, answer verification, sampling, thinking,
  the system prompt and answer templates, follow-up routing, how much of a
  tool's output a chat reads, stall timeout and related options.
- **Tools**: your own tools that call a JSON HTTP endpoint, with starter
  templates.
- **Voice**: on-device voices and pace for reading aloud, and Whisper dictation
  from the microphone.

### Search & Indexing

- **Retrieval**: retrieval options, including reranking, a corrective retry
  when the first search comes back thin, document summaries, how vectors are
  stored, and maximum results.
- **Indexing**: the folders Lattice watches, whether it imports the new files
  that appear in them, and patterns for files to leave out.
- **Web Sources**: the search engines and source finders web search uses, your
  own SearXNG instance, a contact email for Crossref and Unpaywall, and
  whether to read a page from the Internet Archive when it won't load.

### Storage & Backups

- **Vault**: the Markdown mirror of your notes (see [Journal](#journal)), plus
  [backups and export](#backup-restore-and-export).
- **Memory Hub**: lets other AI apps use your library and memories (see
  [Memory Hub](#memory-hub)).

#### Memory Hub

The Memory Hub lets AI apps such as Claude Code or Cursor search your library and
read your memories, within limits you set. It is off until you turn it on, and an
app needs a token you create.

- **Connection & Mode**: run the Hub in this app, or make this device a **Spoke**
  that sends its files and memories to a Hub on another machine. The Hub listens
  on this computer only unless you change its address. Another address is reachable
  from your network over unencrypted HTTP, so use a tunnel that adds HTTPS.
- **Vaults & Sensitivity**: mark each space **Public**, **Personal**,
  **Sensitive** or **Restricted**. No connected app can read a Restricted space,
  and a Spoke sends nothing from it to the Hub. Before a change gives an app
  access to a space, Lattice names the app and asks.
- **Clients & Grants**: create a token for each app and choose the spaces it may
  read and what it may do. The token is shown once. You can replace or revoke it
  at any time; either one stops the old token immediately.
- **Activity & Storage**: a log of what each app asked for and when. It never
  records what was searched for or returned.

**Copy all & disconnect** on a Spoke copies everything from the Hub to this device
first, and only then stops using the Hub.

### Studio & Review

- **Source trust**: how far Studio trusts each site, the bar a claim has to
  clear, and how reliable each checker is.
- **Code hosts**: optional GitHub and GitLab hosts for Review, their tokens
  (kept in your keychain), and what Lattice may publish to pull and merge
  requests.

### System

- **Privacy**: switches for anonymous usage statistics and crash reports. Both
  are off by default, and Lattice doesn't currently send either anywhere.
- **Logs**: recent log messages; search them, filter by severity, export them,
  or clear them.

Spaces are made and managed from the sidebar (see
[Conversations and spaces](#conversations-and-spaces)).

---

## Backup, Restore and Export

All of this is in **Settings → Storage & Backups → Vault**.

### Backups on this computer

**Back up now** saves a copy of your database to the `backups` folder in your
data folder. Earlier backups are listed with **Restore**. Restoring replaces
everything indexed since that backup, and you need to quit and reopen Lattice
afterwards. These backups contain the database only, not your imported files or
models.

### Encrypted off-device backup

**Set up encrypted backup** writes an encrypted archive (`.lattice-backup`) to a
folder you choose, such as a folder synced by your cloud storage service. Setup
takes five steps:

1. Start setup.
2. Write down the 24-word recovery code.
3. Confirm you saved it.
4. Optionally add a passphrase as a second way in.
5. Choose the folder.

Each archive holds your database, imported files, mirrored notes and settings,
but not models. Once set up, Lattice writes an archive daily and when you press
**Back up now**, and deletes the oldest ones beyond **Archives to keep**.

To restore, choose **Restore from file**, pick an archive and unlock it with the
recovery code or passphrase, then quit and reopen Lattice. Keep the recovery
code safe: Lattice never stores it and can't replace it.

### Export

**Export conversations and journals** as Markdown files or a JSON file. They're
written to the `exports` folder in your data folder. To copy a single
conversation, use **Copy conversation as Markdown** from its menu in Chat.

---

## Where Your Data Lives

| What | macOS | Windows | Ubuntu |
| --- | --- | --- | --- |
| Data folder: database (`lattice.db`), settings, backups, exports, Explorer folder indexes | `~/Library/Application Support/tech.lattice.app/` | `%APPDATA%\tech.lattice.app\` | `~/.local/share/tech.lattice.app/` |
| Copies of imported files | `~/.lattice/files/` | `%USERPROFILE%\.lattice\files\` | `~/.lattice/files/` |
| Downloaded models | `~/.cache/lattice/models/` | `%USERPROFILE%\.cache\lattice\models\` | `~/.cache/lattice/models/` |
| Logs (one file per day, about a week kept) | `~/Library/Application Support/lattice/logs/` | `%LOCALAPPDATA%\lattice\logs\` | `~/.local/share/lattice/logs/` |
| Markdown mirror of notes (if turned on) | `~/Lattice/` | `%USERPROFILE%\Lattice\` | `~/Lattice/` |

Lattice is pre-release and doesn't migrate data from earlier pre-release builds.
If a new build can't open your database, quit Lattice, move `lattice.db` aside,
and start again; then restore what you need from an export or backup.

---

## Getting More Help

- [Getting Started](getting-started.md): installation and first launch
- [Advanced Features](advanced-features.md): deeper detail for power users
- [Troubleshooting](troubleshooting.md): fixes for common problems
- [FAQ](faq.md): short answers
- [Error Codes](error-codes.md): what error messages mean
- [GitHub Issues](https://github.com/J-Reed700/lattice/issues): report a problem
