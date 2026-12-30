# hurairah

A terminal AI coding tool for local model servers. Plain Rust, no dependencies.

## Build and run

```sh
cargo build --release
./target/release/hurairah --ip 127.0.0.1 --port 8080
```

- `--ip`, `--port`: the server (default `127.0.0.1:8080`, PolyStrata's and llama-server's default).
- `--model`: optional. The model the server has loaded is used; give this only to use another one.
- `--key`: the API key, only when the server was started with one.
- `--searx URL`: for `/research`, search the web through this SearXNG instead of DuckDuckGo.
- `--time MIN`: for `/research`, how long it goes on with no new fact before it stops (default 60).
- `--web [PORT]`: the chat as a web page too, for a phone or another computer on the network, over HTTPS (default
  port 8765). See [Web page](#web-page).
- `--web-port N`: the web page's port, the same as `--web N` (`--port` is the model server's).
- `--password TEXT`: the web page opens with this password, digits or words, instead of a new PIN each run. Other users
  of this computer can see it in the list of running programs.
- `--no-password`: the web page opens with no PIN and no password. Anyone on the network can then use the chat and run
  commands on this computer: only for a network you trust.
- `--web-plain`: the web page over plain HTTP, not encrypted (for a test or a device that cannot take the
  certificate).

At start it asks the server about the model and shows what it learns: the model name, the context length, the
thinking levels, whether it takes images, and the server build. Under each answer it shows how much was read and
written and how fast, and how full the context is:

```
read 3000 tok at 2000 tok/s (+200 cached) · wrote 22 tok at 20.0 tok/s (~16 thinking) · context 3222/32768 (9%) · 2.8s
```

The numbers come from the server; where it leaves one out, hurairah times it itself and marks it `~`.

When a whole request is over (all its turns: tool calls, steps, checks, the testing turn), one more line sums it up,
from the message you sent to the end (the advisor's questions included):

```
· done in 1m 23s · 6 turns · 7 tool calls · 3 steps · read 11,000 tok (+15,000 cached) · wrote 2,000 tok (~700 thinking)
```

`stopped in` after Ctrl+C; `· 1 repeat caught` when a repeat was caught.

Works on Linux and in Termux on Android (needs `stty`, which both have).

## Using it

Type a prompt and press Enter; the answer streams back. Thinking shows dimmed above the answer (`/thinking` hides
it). Until the first word comes, a line shows the prompt being read (`reading the prompt 1500/3000 tokens (50%)`)
or that it waits for the model, with the seconds, so it never looks stuck.

While you type, the line is on a grey band one row high (a long line wraps onto more), so it is clear where the
input is; a line you send stays as typed, without the band.

Editing the line: Left/Right move the cursor, and typing, Backspace and Ctrl+W (the word before it) work there;
Enter sends the whole line. Ctrl+U clears it.
Up/Down go back and forth through the lines you sent (kept between runs in `~/.hurairah/history`, the newest
500); past the newest comes back what you were typing. A line from there can be edited and sent. When the `/` menu
is open, Up/Down move in it instead.

Type `/` at the start of the line for the commands (Up/Down to pick, Tab or Enter to take one):
The list shows 6 at a time: Left and Right turn the page when it has more (on a line that is shorter, Left and Right move the cursor).

- `/effort <level>|auto`: the thinking level (`/think` still works). `auto` (where the model has levels): each
  `effort: <level>` line the planner writes in its answer sets the level for the requests after it, in this turn;
  without such a line the server's default is used. Grey when the server lists no levels for the model; until you pick one, the server's default is used.
  A step's turn of `/steps` (a `/fission` worker's too) thinks at the level you picked when it is not `auto`, else
  at its to-do item's own `effort` (the planner gives each step one), else at `medium`, each only when the model
  has it.
- `/thinking`: show or hide the thinking (`/thinking on|off` sets it). Hidden, a line counts it while it runs (`· thinking · ~120 tokens · 4.1s`) and `· thought for 4.1s (~120 tokens)` stays above the answer.
- `/auto-scroll`: on by default. Off (`/auto-scroll off`), what an answer or a research prints is held until it
  ends, so a terminal that jumps to the bottom on new text (Termux does) lets you read what is above. Any key shows
  what is held so far.
- `/search`, `/command`, `/research`, `/todo`: turn a tool on or off (`/search on|off`, `/command on|off|auto`).
- `/calls N`: tool calls for one turn, 24 by default (1 to 200); `/calls` alone says how many. Past them the turn
  ends and the work goes on in one new turn.
- `/compact`: the model writes a summary of the chat, and the chat goes on from it, to free the context. It takes
  no argument. The summary request goes at the end of the chat as it is (the same start as the last request, so the
  server reads only that request), with no thinking. The new chat is the system prompt, one message with the summary
  and what is kept word for word (your first request, the to-do list with what is done, the files written or edited,
  the last two tool results), and the model's short answer to it; your next message comes after them.
  `· compacted: ~24000 tokens → ~2400` says how much it freed.
  An error that the last look at a page showed is put with the summary, until a look shows the page right.
- `/auto-compact on|off|N`: on by default at 75%: before every request (a message of yours, a step, the answer after
  tool results), once the next prompt would be that much of the model's context, the chat is compacted first, as
  `/compact` does, and the request goes on from it. In the middle of a turn your last message follows the summary as
  it is, with a note that work on it had started, so it is not started again. The next prompt's size is the server's
  count for the last prompt and its answer, and a guess for what came after. With too little room left for a summary,
  or when it fails, the chat goes on from what is kept word for word. A request the server refuses as longer than its
  context is compacted that way and sent once more. A `/fission` worker is compacted the same way, inside its own
  chat. `N` is 30 to 95; `off` goes back to cutting older tool results near the end of the context (that changes the
  chat's start, so the server reads it all again). The chat before each compaction is kept with it: `/resume` draws
  the whole chat, with a line where it was compacted.
- `/stall N`: seconds the server may send nothing during an answer (no text, thinking or prompt progress), 180 by
  default (3 times that before the answer's first sign); past them the answer is stopped as the server failing
  (`the server sent nothing for 180 s`). `/stall 0` never stops; `/stall` alone says how long.
- `/continue ask|auto|off`: what happens when the server stops while answering (it was stopped or crashed, its
  stream broke, or it went silent past `/stall`). `ask`, the default: `· the server stopped while answering`, then
  `Continue from where it stopped? [Enter: yes · n: no]`. Yes waits for the server to answer `/health` again (every
  2 s; Ctrl+C stops, 15 minutes at most) and sends the same request with what was written. BadPolyStrata goes on
  from its last checkpoint on disk (the KV cache and the model's state, kept in `<project>/.hurairah/resume`), so it
  reads only what came after it, and the thinking or the text goes on where it stopped. It sends the text written
  again first; what matches the screen is not drawn again (`· the server goes on from its checkpoint (N tokens)`).
  Another server answers from the start, and a line says so where its text differs. `auto` does not ask; `off` only
  says the answer failed, as before. With a temperature above 0 the text written stays as it is, but what follows
  can differ from what the first answer would have written. While an answer is written it is saved with the chat
  every 2 s, so if hurairah itself stops, `/resume` shows the chat as `its last answer was cut off` and asks the same
  question when it is opened.
- Small work (written with no plan, at most 350 lines) is kept short: after its first run that went well the model is
  told that the test comes in a turn of its own (and after it wrote a new program, to run it), that test is one command with up to eight inputs and no test file,
  what the review found is fixed once and not reviewed again, and these turns think at `medium` when your level is
  higher, as does the first one once a new program is written. The program itself is written at your level.
  In a project of up to 800 lines of code, with no plan, an answer that thinks for some 14,000 characters before it
  writes or runs anything is stopped and asked, at `low`, to act on what it has.
- `/tests on|off`: on by default. A request that changed project files (not notes or text) ends with one more turn
  (`· tests: 2 files changed, testing them`): the model runs the project's tests or writes one for what changed,
  reads the output and logs, adds logs where something fails, fixes it, takes the logs out and goes on until it
  passes. Once per request, after its steps; it needs `/command` on and a project index. What the testing turn
  changes is read by the code reviewer like any other part. A code file it makes that nothing else in the project names
  is there only for the test (a script, a tool that sends clicks): it is not reviewed, its errors become no steps, and a
  change to it is no change to the work. The testing turn runs the program itself, with a time
  limit, and reads its output and exit code: `ls`, `file` or a build only show that it exists. A program that keeps
  running (a window, a server) passes only with evidence (a server answering, its logs, `xvfb-run` with `xdotool`
  or `xwininfo` where installed), and when it cannot be checked the model says so. A testing turn that only looked
  at or built the files is asked once to run it (`· tests: the program was only looked at or built, not run`);
  still no run, you are told (`· tests: no command ran the program, so it is not known to work`).
  Its answer ends with a result line (`Result: works`, `Result: fails - ...` or `Result: not shown - ...`; asked for
  once when it is missing), and the request ends only on `works`: with any other result, or a last picture that is
  blank, the work goes on (`· tests: the work is not shown to work (...): going on with it (1 of 2)`), twice at most
  and once when that changed nothing of the work (scripts in hidden folders do not count). When only the
  user's own clicks and keys were not shown, and no installed tool can send them (`xdotool` with `Xvfb`), nothing goes on
  for that: the result is opened, and the request ends with `· try the clicks and keys yourself, ...`.
  Still not shown, the request ends with that in red (`· this work is not shown to
  work: ...`). That holds too when the code reviewer reads the testing turn's changes first, or cannot read them.
  "Works" is believed once the result was opened after the last change: when no look since then showed it right, hurairah
  opens it itself, as the plan says or else the page the changed files belong to (`· tests: opened index.html: ...`). An
  error or a blank picture there makes the result "fails", and the request goes on with the report. (A page that asks a
  server for things and is not served, and a program no plan says how to open, are not opened this way.)
  Steps that ran after the test are tested again, which counts as one of the two. The testing turns get
  the request word for word and go through what it asks for, one thing at a time.
- A window or a page is looked at with `look.sh` (hurairah writes it to its home folder and tells the testing turns
  and the workers of it): `sh ~/.hurairah/look.sh out.png 4 page.html` (or a command in place of the page) opens
  it on a hidden display in the browser that is installed, takes a picture after 4 seconds, stops it, and says what
  the picture shows (its main colours with the box each fills, and the picture as text) and what the page said: its
  errors, its console, and the scripts the browser refused to load. It needs
  `weston` with `weston-screenshooter`, or `xvfb-run` with ImageMagick's `import`; where neither is there it is not offered.
  Some versions of weston give their pictures upside down: the script asks once, with a small picture it knows, and turns
  them (`~/.hurairah/look.flip` keeps the answer for that version).
  When the graphics card gives the page no WebGL (a model can fill its memory), the page is opened again and drawn by the
  processor, and the report says so.
  The play: with `LOOK_INPUT='click key:space'` before it (xdotool's key names, `click` or `click:X,Y`), after the
  picture it takes a second one a second later, sends that input with `xdotool` on the hidden display's X server (Xvfb,
  or Xwayland for weston), takes a third, and says whether the work moves by itself, whether it answered the input
  (`NOTHING ANSWERED THE INPUT`), and what the page said after it. A work that stood still and did not answer, or a page
  error after the input, fails the look. It needs `xdotool` and ImageMagick's `compare`; without them the report says
  the play could not run. The plan gives the keys and clicks the user uses (`input` in the to-do list), and the look that
  a test's "works" has to stand plays with them (or with a click, Space, Enter and Up when the plan gives none).
- Logic is tested without a screen: the programmer keeps rules, state, movement, maths and scoring in functions with no
  drawing or input in them, each with a test on real cases (a page's script stays a plain script that node can load
  too, where node is installed), and the planner puts that step before the one that draws it. A step the plan says shows
  nothing, that wrote code and was checked only by a look, is asked once for a test of its logic
  (`· step 2/5: its only check was a look at the screen, asking for a test of its logic`).
- The result is opened after each step (needs what `look.sh` needs, and `/command auto` or a yes for the chat). The
  plan says how the user opens it (`open` in the to-do list: a page's file or address, or the program's command) and what
  must be seen after each step that changes it (`shows`); a plan that says neither for work with a page, or shows
  nothing in its first two steps, is sent back once. The user's own words go first: a page the request opens from disk
  is not looked at through a server, whatever the plan says (a plan that starts one is sent back once, as
  is one that leaves such a page loading module files, which a browser refuses from disk). After a step's turn hurairah opens it itself, exactly so
  (`· step 2/5: opened index.html: ...`): a page that reports an error, a program that crashes, or a picture that is
  blank where something was to be seen or was seen before goes back to the step with the report, twice at most, and
  then the step did not end well. A picture that is right is given to the step once, to compare with what it was to
  show; after the last step the testing turn does that. A look the step took itself in the same way since its last change counts. A page that only waits for a later
  step's file is not failed, nor is a step whose `shows` says nothing a picture can tell (no error, one colour).
  When the request itself asks for an empty window ("تطبيق بلغة c واجهة فارغة", "an empty window in C"), a picture of one
  colour is right, as long as a window did open: `look.sh` takes the display's colour before the program starts and
  compares (the display is dark green then, so a black window is told from none too). While
  nothing was ever drawn and later steps show more, a blank picture is passed on to them after the two turns, and told. `HURAIRAH_LOOK=/path/script` puts a script of your own in the place of `look.sh`.
- A message that says something is wrong ("the screen is black, find why", "ما تشتغل") is looked into before the model
  starts: the page it names, or the project's own, is opened as the user does (`· opened index.html before the work: ...`),
  and the calls in the files it loads are checked against the libraries' own definitions (`· checked the calls in the
  files: 1 against the library's own definition`). Both go beside the message as facts, with how to look again and where
  the libraries' readable source is; what is to be done stays the message's word. A page that asks a server for things is
  opened only at an address that the message gives (`http://localhost:3000`). The check needs a library that the
  project's files name by its address or have in `node_modules`: one that is there only as a minified copy is not read.
- The planning looks around only so much: after 8 calls that look, the model is told that the plan is due, and after 14
  only the plan is left to call (`· command not run · 14 looks for one plan is the most: asking for the plan`).
- A step whose `shows` says that nothing is seen yet ("the page is still blank") is not sent back for an empty picture,
  nor for a missing file that a later step names. Its other errors count as always.
  One that leaves its check to another step ("no separate check, verified in step 3") passes a picture that is still
  blank too, as long as nothing was drawn before it.
- A step that wrote its part and then only repeats a check script of its own (`node -e ...`, `python3 -c ...`), whether it
  fails or passes, is not called failed for that: the result is opened as the user does. When it shows something and reports no
  error the step is asked for what is missing, or to end; when it does not, the step goes on as before.
- While a request is planned nothing is installed or downloaded with a package manager (`· Did not run ... · npm installs,
  and this is the planning`), unless the request speaks of it: the plan says what is missing, and it is your choice.
- `/steps on|off`: on by default. Once the model has written a to-do list for a request (the planner does), each
  open step goes to it as a turn of its own (`· step 2/5: ...`): it thinks about that step only, writes its part,
  runs its check (a test, a build or a run) with the command tool and fixes it until it passes, searching when it
  does not know something; then the next step comes. A step whose turn ran no command is asked once to run its
  check (`· step 2/5: no check ran, asking for it`; only with `/command` on, and `/command auto` runs them without
  asking). A step it did not mark done is done once its turn is over. The turn that writes the list only plans: once
  the list is saved (its result names the step that comes next), the planning answer finishes in text with no tools offered (a call it writes anyway is not run:
  `· the plan is saved: the calls in this answer wait for their steps`), and step 1 starts by itself, so no code is
  written before it and the planning turn cannot loop. A step is marked done only in its own turn: other steps a turn marks done stay open
  (`· kept open (each is done in its own step): ...`) and still come as their own turns, where code that is written
  already is checked, tested and reviewed. A step's turn writes at most 150 lines at a time, and no more than 150 lines of code without a check between them: a write, an edit's new
  text or a command that writes a code file over that is refused before anything is written (a little over, up to 210, is let through)
  (`write big.py · not run: 300 lines at once (at most 150 in a step)`), and the model writes a part, checks it and
  adds the next. What the planning turn marks done before any code is written (its
  research) stays done: research is part of planning, never a step (this holds for a new plan only: on the list
  there is, a step is done only in its own turn). A new plan (one that shares no step with the list there is) is
  sent back once in a request for its size, and the next one is saved: more than 6 steps, or more than 3 for one file
  (`todo · not saved: 7 steps is a lot for this work, asked once`), since each step is a turn with its own look, check
  and review; or a plan of one or two steps where one lists 10 parts of work or more. A step is a piece of about 150
  lines that can be run, not one function. A list sent with
  `"keep": true` is saved as it is. The list there is given again (to mark a step done) is never checked. The planner brings the programmer's instructions and keeps the steps to
  what your answers chose. Each step's message lists the files later steps create, and a step
  (or a `/fission` worker) that creates one of them, with the write tool or a command, is refused with the step it
  belongs to (`write main.c · not run: a later step's file`); changing a file that exists is not refused. The programmer expert always comes with the planner. Small
  work has no plan: a request writes up to 250 lines of code directly, then its review and its testing turn come. Past
  that (a little over, up to 350, is let through), with no planner, list or step yet, a write or edit of a code file (or a command that writes one) is not run
  (`over 250 lines of code, plan first (the planner, then the steps)`), even when the advisor passed the prompt as clear. Naming `@experts/planner` is not calling it: the gate stays until its instructions come back.
  What the request names comes before code: a code write waits for every named expert and every named skill that is
  not saved yet (`write · not run: first the planner expert, ...`), and loading such a skill says to make it first.
  In a request that named its experts, an answer that writes the program as code blocks in its text before any plan
  (15 lines or more) is dropped once and asked for the plan. A step's check builds the project when it has a way to build. An answer that writes the same
  piece again and again while it streams, spaces aside (a copy one level deeper counts), is stopped, dropped and
  asked again (`repeat caught · text: ...`). A turn outside a step that makes the same call three times in a row does
  not end there: those calls leave the chat and the model is asked to go on; the next time, for its final answer
  with no tools. Ctrl+C stops; at most 40 steps for one request. Off, the model works through the list in one go.
- `/fission on|off`: on by default (needs `/steps` and `/todo` on). Each step of `/steps` runs as a worker: the
  same model with messages of its own, so the chat does not grow with every step's turns. See Fission below.
- `/code-reviewer on|off`: on by default (needs `/command` on). Each part of code written is read by the code
  reviewer once it is over: a step of `/steps` after its check has run, or, when no step drives the work, an answer
  that changed code (`· code review: reading what this part changed (calc.py)`). It reads only what the part
  changed (a diff taken from the files as they were when the part started, so it works with or without git and
  after commits) and looks for bugs, logic errors (a state left active, something set up and never connected or
  never reached), useless code and a clearly better algorithm. It traces the program's flow from its entry point
  through the part: code that builds but never starts its work, or starts it on something already freed, is a
  finding. Build output and dependency folders (`build/`, `target/`, `node_modules/` and the like) are never part of
  the project's files, in a git project with no ignore file too, so the reviewer reads the code and not what a build
  generated. It does not nitpick: a finding needs a concrete
  reason (the input and what goes wrong, the line never used, the cost), style and taste are never reported, and a
  line with a comment giving its reason is not called useless. Findings come back as a turn that fixes them and runs
  the check again (`· fixing what the review found (round 1 of 2)`); after 2 such rounds a last review says what is
  still open, which is written to `.hurairah/review.md`. Notes, plain text and lock files are not reviewed. The
  reviewer asks at the end of the chat (like the advisor), so the server's cache is kept, and its message is not
  kept in the chat. When the chat is too full for the review to fit after it, the chat is compacted first (as
  `/compact` does, with your last message and its answer kept after the summary) and then reviewed; with
  `/auto-compact off` the work goes on without that review. Each step, a piece of about 150 lines, is written, checked and reviewed before the next; a
  line that is there for a reason the code does not show (a version, a system, a compiler, a bug it works around)
  gets a short comment saying it. The request's summary line counts the reviews (`3 reviews (2 findings to fix, 1
  open)`).
  A build or a test that fails outside a step (a turn of its own, the testing turn, a review's fix turn) with 3 errors
  or fewer, or in work small enough to have no plan, is fixed in that turn. With more it is not
  fixed there: the turn ends (calls after it are not run), the errors in its output (file, line, message: the
  usual compiler and test-runner forms) go to the planner (`· cargo build failed with 2 errors (src/a.rs:12, ...):
  the planner makes them fix steps`), and it adds one fix step per error, or per group of errors in the same
  function, to the to-do list. A group it leaves out gets a step made from its errors. Each fix step gets only the
  lines around its errors (20 above and below, and the function's first line), changes them with the edit tool,
  runs the same command again as its check and is reviewed like any other step. Inside a step, a failing check is
  fixed by that step. At most 3 failures per request become fix steps; it needs `/steps` and `/todo` on.
- `/edit-only on|off`: on by default. A file that exists and has text is changed with the `edit` tool, only in the
  lines that need it: the `write` tool refuses it (but for a file of 40 lines or fewer that a program of three times its
  length or more takes the place of), a command that would write a whole code file over it (`>`,
  `tee`, `cp`, `mv`, `dd of=`) or change it in place (`sed -i`, `perl -i`) is not run
  (`· Did not run ... · it writes src/a.rs again whole: use edit`), and an
  edit that replaces or takes out more than half of the lines of a file over 40 lines, alone or with the step's
  earlier edits to it, is refused and the model is pointed to smaller edits (lines only put in, like a new
  function, do not count). `>>`, logs, notes and files outside the folder are not
  checked; files the request started with `write` are not counted. Off, files may be written again whole.
  All are on by default and kept between runs in `~/.hurairah/settings`, with `/thinking`, `/auto-scroll`, `/notes`
  and `/effort` (a level is used again only when the model has it). A save writes only the switches changed in that
  run, so two hurairah at once do not undo each other's switches, and a line it does not know stays. See Tools below.
- `/approval on|off`: auto approval, on by default. On, nothing asks for a yes: the model's commands, `/init`'s
  build checks and a topic's test programs run without asking, and a topic that found nothing new for 3 rounds goes on
  (until the model finds nothing left, or Ctrl+C). `/command off` still takes the tool away.
- `/advisor on|off`: on by default. On, after each prompt you write the advisor works through its own experts
  (`include/experts/advisor`), each on a request of its own at the end of the chat, so the server reads only the
  advisor's message and the chat's cache stays:
  1. The questions expert reads the prompt. A greeting, thanks, small talk or a clear request gets no questions;
     when it says a prompt needs none, it reads it a second time with no way to say that (`a second look before it
     goes as it is`), and a request that leaves a choice open is asked about.
     For a real request the questions go in two layers, each a request of its own to the questions expert, in
     this order: the builder's layer (how it is made: languages, libraries, frameworks, versions, the project's
     layout and parts, front end and back end, where it runs, its data, how it is tested; in another field the
     same idea in that field's terms), then the user's layer (what it does, its features and ideas, how it looks
     and is used), which is asked knowing the first layer's answers
     (`advisor · questions expert · builder's layer: 4 areas: ...`; nothing is listed per topic). The builder's
     layer first writes down what your message already settles (`settled by your message (not asked again): ...`):
     every later request is told never to ask it again or offer something in its place, and what has to be
     chosen together with a settled thing (the languages, libraries or tools that go with it) becomes an area.
  2. The advisor turns those areas into questions with options. The model decides how many questions and how
     many options each has, by the question (two, many, or combinations of options that fit together; an open
     question, like a name, has none). No option bundles two features: something the work may or may not
     include is its own yes/no question. The option the model recommends shows `(Recommended)` and is picked
     when the question shows, so Enter takes it (an empty piped line too). Each question ends with a
     `Your answer:` row: move onto it and type right there, Enter sends it and the next question comes.
  3. Once a round is answered the questions expert looks again (`is the prompt enough now? (round 2 of at most 3)`):
     it names the detail areas your answers opened, the advisor writes their questions with every earlier answer
     kept (never a question twice), and it stops at "enough" or after 3 rounds.
  4. With `/skills on`, for work, the skills expert names the skills it needs (`@skill/<name>` is added to the
     prompt) and says for each new one where it is saved: this project, when it is about this project's own files
     and choices, or every project, when it is a general craft (`skills expert: name (new, this project), ...`).
     Saved ones are loaded before the work; missing ones are listed under the new prompt (`skills to make first`),
     and your yes to send it is the one yes for all of them: the model researches each, writes it and saves it
     where the skills expert said, then loads it.
  5. The prompt expert writes the new prompt from your prompt and every answer; it is shown with the experts the
     request needs, and you pick which one is sent (the new one, or yours as you wrote it).
  Ctrl+C at any step sends nothing. A prompt is also sent as it is when the advisor fails. None of this is in the
  chat: it holds only the prompt that was sent. Commands (`/...`) and `@learn` are not advised. With
  `/experts on` the questions expert also picks the chat's experts, questions or not: `@experts/planner` goes with
  every request to make, build, write, change, fix or design something (not with a question or small talk),
  `@experts/programmer` when the work touches code; a clear request is sent with them added
  (`advisor: the prompt is clear · experts: planner, programmer`).
- `/jasosa on|off`: the `@jasosa` tool, on by default. Grey in the menu (and it says why) when the engine takes
  no note records (BadPolyStrata with jasosa); there the tool is not offered at all.
- `/notes`: turn notes on or off (`/notes on|off` sets it). On by default: a research writes `Notes.md` in its
  folder, what was found where and what was noticed along the way.
- `/learn`: lessons from your corrections and topics learned in depth (`/learn on|off`, `/learn list`,
  `/learn remove L3`, `/learn remove T1`, `/learn text on|off`, `/learn notes on|off`, `/learn facts on|off`). See
  Lessons, Facts and Topics below.
- `/init`: learn the project hurairah runs in and write its `AGENTS.md` and notes (`/init again`, `/init status`,
  `/init apply`, `/init on|off`). See Projects below.
- `/resume`: the saved chats, last used first; `/resume N` goes back to one (typing after `/resume ` narrows the
  menu by number or title). Going back clears the screen and draws the whole chat again: every question,
  answer and tool line (the thinking too when `/thinking` is on). Each chat is saved after every answer in
  `~/.hurairah/sessions/` (or `$HURAIRAH_HOME/sessions/`), and every 2 s while an answer is written: a chat whose
  last answer was cut off shows it and asks to go on from there (`/continue`).
- `/new`: clear the screen and start a new chat; the last one stays in `/resume`.
- `/clear`: the same as `/new`.
- `/exit`: quit.

Ctrl+C stops an answer or a research, or clears the line. Ctrl+D on an empty line quits. Pasted text keeps its newlines.

Without a terminal it reads one prompt or command per line: `printf 'hello\n' | hurairah`.

## Tools

The model has its tools and calls them itself when a request needs them; you do not have to name them.
`what is the newest rust version?` searches, `run ls -la` runs the command, and one message can ask for several:
`run time --help, then search what time does and compare`.

While the model writes a call, it shows as it comes: a line `· writing command` (or the tool's name), then what
the call says, dim: the command, the lines of a file it writes, the search, the to-do items. The line under the
answer gives the writing speed and tokens, counting the call. A call the model writes as text (a server that does
not parse calls) is whole only at its end: until then a live line shows `· writing a tool call · ~N tokens · speed`,
then the call is drawn the same way.

- `search`: one web search; reads the best parts of the top two pages. Line: `· Searched "rust 1.97"`.
- `map`: the project's index, once `/init` made one: `tree` (folders and files), `file` with a path (its outline
  with line numbers, the project files it uses and the ones that use it), `find` with a name (where it is
  defined). It answers from `.hurairah/map.jsonl`, not by reading files. Before each message the index follows
  the files (only changed files are read again; `· index: 2 files changed`), and a chat starts with a short tree
  of the project in the system prompt. Line: `· Map · src/main.rs`.
- `command`: runs a shell command (`sh -c`) in the folder hurairah started in, 60 s at most, stdin closed;
  the model gets the exit code and the first and last 4 KB of the output. Line: `· Ran ls -la · exit 0 · 0.1s`.
  The command runs in its own process group: past 60 s (or on Ctrl+C) the whole group is stopped, with the kill
  system call (not the `kill` program, which differs on Termux), and whatever it left running in the background (a
  server, a `&` job) is stopped when it ends, so a command never keeps the chat waiting. The model is told to give a
  command that does not end on its own its own `timeout`, run servers in the background and read their log.
- `job` (with `/command` on): a command that does not end on its own (a dev server like `php -S`, a watcher) goes
  with `"background": true`: it runs on as job 1, 2... in its own process group, and the call comes back after
  about 3 s with its first output (`· Started job 1 · php -S 127.0.0.1:8000`). The model then tries it with other
  commands (curl, a test), reads what the job wrote since the last read (`job` read, which waits up to 10 s for
  something new; reading a job that still runs is never a repeat), and stops it (`job` stop).
  Every job still running is stopped when the answer to the message ends (`· stopped the job left running: ...`),
  when hurairah quits, and at most after 10 minutes. Output kept per job: the last 64 KB, 4 KB per read.
  Before each one it asks `run? ls -la` as a list like the `/` menu (Yes, No, Always: Up/Down and Enter, or `y`, `n`,
  `a`; Always is for the rest of the chat); `/command auto` or `/approval on` stops asking,
  `/command off` takes the tool away. Ctrl+C stops a running command. Without a terminal nobody can answer the
  question, so a command only runs with `/command auto`.
- what `write` and `edit` put in is looked up: the calls in the new text are found in the source of the libraries the
  project names itself (script addresses in its files, fetched once into `~/.hurairah/libs` with `/search` on;
  `node_modules`; python modules; crates; system headers), and the definitions go back with the result. A call with more
  arguments than the function takes is said first, with what was probably meant.
  What is wrong whatever object it is on (a constructor with too many arguments, or with two in each other's places:
  `new Mesh(material, geometry)`) has to be fixed: a turn that leaves it in a file is sent back for it, once for each call.
  Each step is told where these sources are on the disk, so it does not search a minified copy.
- `edit` (with `/command` on): changes part of a file that exists. Either `old` and `new` (the old text must be in
  the file exactly once; 0 or several matches is an error that says how many and at which lines) or `start`,
  `end` and `new` (those lines, from 1, become the new lines; `end` = `start` - 1 puts lines in, an empty `new`
  takes them out). The model gets back a short diff and the new lines around the change with their numbers
  (`· Edited src/a.rs · lines 12-14 → 3 lines`). Paths stay inside the folder. Asked about like a command (the
  diff shows first); `/command auto` or `/approval on` does not ask.
- `write` (with `/command` on): writes a new or empty file, in parts of about 150 lines (the next parts with
  `append`, which adds only to a file this request started). A file that exists is refused with `/edit-only` on.
  Asked about like a command.
- `research`: the deep research below; its report goes back to the model, which writes the answer.
- `todo`: the model's own to-do list for a request with several steps, printed as it changes.
- `/raw on|off`: off by default, the answer is drawn as markdown in the terminal: ``` fences as a box on a grey
  ground, `# headings` bold, `**bold**`, `*italic*` and `` `code` `` styled, `- items` as bullets, and in a
  ```` ```diff ```` block `+` lines green and `-` lines red. A line is drawn when it is complete. On, the answer
  goes out as the model wrote it (the marks stay). Pipes always get the text as written.
- `expert` (`/experts on|off`, on by default): the model calls it for a kind of task and gets that expert's
  instructions back to follow for the request. Now there are two: `planner` (`include/experts/planner.txt`: the goal, the parts, what to look up, which experts, the order of the work and a checklist) and `programmer` (`include/experts/programmer.txt`):
  git, timing and input logs, step by step edits, checks of libraries and versions, tests, index.md, Todo.md,
  Notes.md, and /learn for what it learns. `@experts/programmer` or `@experts/planner` in a message asks for it; an expert can call another one; `/experts off` takes it away.
- `skill` (`/skills on|off`, on by default; `/skills list` shows them): a skill is a folder with a `SKILL.md` (name, description, body), global in `~/.hurairah/skills` or per project in `<project>/.hurairah/skills` (the project one wins on a name clash). The model sees the index (name: description) and loads a skill when a request matches. The `skills` expert (`@experts/skills make a skill for ...`) understands the subject first (questions, research, files), then writes the skill; it designs only when you name it or an advisor says so, shows the draft and asks before saving (`/approval on` saves without asking); saving never overwrites. A skill stays general: the craft, never one request's names, titles, sizes or
features, which belong in the prompt and AGENTS.md; a skill the advisor named for every project that holds what the
request quotes, a size or a number from it is not saved, and the model is told which details to take out.
- `jasosa` (only where the engine takes note records, BadPolyStrata with jasosa; `/jasosa on|off`): the model fixes
  its own answer with note records and nothing else. Give it a question and its right answer, e.g.
  `use only @jasosa so that you answer this right: "..." The right answer: ...`. The model then calls, by itself:
  `ask` (a fresh run on the question, with no chat and no saved lessons: its answer, whether it is right, and its
  thinking one sentence a line, each with the step it starts at), `note` (a short note put into that thinking at a
  step it picks, as a note record that is not saved; the run again, and the new answer) as many times as it takes,
  then `save` (the regression set first; a changed answer keeps it out; then a lesson, L1...). A note may not give
  the answer away: one that holds it is refused, and so is one a judge says names it in any wording, so the record
  is about how to think. Saving asks first (a list like the `/` menu; `/approval on` saves without asking; with no
  terminal and approval off nothing is saved). Its calls are counted apart: at most 24 per message.

`@search`, `@command`, `@research` and `@jasosa` in a message point the model at a tool (the message is sent as typed);
typing `@` shows them, greyed when off. A tool that is off is not offered, and the model is told it exists and how
to turn it on, so `@search what is llm` with search off gets an answer saying so.

At most 24 tool calls per turn (`/calls N` sets it, 1 to 200). The same page or window is looked at 3 times in a turn at
most while no file changes, whatever the seconds. When much is read and nothing written (a long file to translate), the
model is told to go in batches of 100 items and write each before it reads the next, and thinks at `low` from there; what it writes to a data file that
was there goes to its end. Once the chat was compacted with nothing written, only 6 more reads run until something is. Such work goes on past the limit for up to 8 more turns, while
each of them writes. A turn that reaches the limit says where it stopped and the work goes on in one new turn where the limit starts again (a step of `/steps` gets its own). When the context is over 80% full, older tool results are cut to a few lines.

How the calls travel: when the model's chat template knows tools (read from `/props`), they go as OpenAI `tools`
and come back as `tool_calls`. Otherwise, or when the server refuses tools (llama-server needs `--jinja`), the tools
are described in the system message and the model writes `CALL <tool> <json>` lines; results go back as
`RESULT <tool>` messages. Call markup the server did not parse (`<tool_call>...</tool_call>`) is run too, and the
chat switches to the text form.

When the server sends the answer inside the thinking (a template whose end-of-thinking mark it does not know),
the text after `</think>` is shown as the answer, and a reply that came only as thinking is used as the answer.

## Projects (/init)

The first message in a project with no index sets one up by itself (with `/init on`, the default): an empty folder
gets `.hurairah/`, an `AGENTS.md` that holds the request it starts from, and an empty index that follows the files
as they are made (`· empty project: made .hurairah/ and AGENTS.md from this request`); a few short
files (up to 6, 500 lines in all, data files not counted) are only indexed, as they are read faster than learned; a folder with more is learned
by the whole `/init` first, with no questions, no review and no build checks (`· this project has no index yet:
learning it first`), its AGENTS.md (or the draft beside yours), notes and index are saved, and then the message
goes with them. Ctrl+C stops it, keeps the index and does not send the message. `@learn` does not start it. Type
`/init` to learn it again with the review and the questions.

hurairah runs in a project: the nearest folder above the one it started in that has `.git`, else that folder
(`$HOME` and `/` are never a project). Everything it keeps about a project is in `<root>/.hurairah/`, which git
ignores by its own `.gitignore`. A chat in a project starts with the project in its system message: the root,
`AGENTS.md` (or `CLAUDE.md`, cut to 6000 characters) and `.hurairah/notes.md` (at most 1200), the same for the whole
chat so the server's prompt cache keeps it. The notes say when /init wrote them, and that the user's request comes
first where they differ (a folder can be used for something new). The banner says what it has:
`project ~/code/x · AGENTS.md ~900 tokens · notes ~120 tokens`, or `/init learns it`.

`/init` learns the project, on its own thread (Ctrl+C stops it and keeps what was learned):

1. A scan by code, no model: the files (`git ls-files`, else a walk that skips `target/`, `node_modules/`...),
   their language, size, hash, an outline of the lines that define things and what each file imports or includes
   (Rust `mod`/`use crate::`, Python, JS/TS, C/C++ `#include "..."`, Java/Kotlin, HTML `src`/`href`, CSS `@import`,
   shell `source`), in `.hurairah/map.jsonl`. Imports are matched to project files when the map is read, so a
   library matches nothing and a file added later is found.
2. The model reads the outlines a few files at a time, then up to 20 whole files (README and build files first),
   and drafts `AGENTS.md`, notes, up to 5 questions for you and the build and test commands it found. What it
   learns is kept in `.hurairah/knowledge.json` after every step; a later `/init` reads only what changed.
3. Up to three build, test and lint commands are run in the root by the `/command` rules (off runs none, ask asks
   before each, 5 minutes each; commands that change things outside a build are never offered). The results go at
   the end of the notes: `` `cargo test` works (exit 0, 3.2s) ``.
4. A review shows `AGENTS.md` (whole when new, as a diff when it changes) and the notes:
   `Save AGENTS.md and notes? [Y/e/n]`. `y` writes them, `e` keeps both as drafts in `.hurairah/` to edit
   (`/init apply` writes them), `n` writes nothing. An `AGENTS.md` hurairah did not write is never replaced: the draft
   goes to `.hurairah/AGENTS.draft.md`.
5. The questions the code could not answer, one at a time; answers go at the end of the notes (Enter skips one,
   Ctrl+C or a `/command` stops asking).
6. With `/learn on`, project lessons: the model writes up to 8 short questions that `AGENTS.md` and the notes
   answer, each with the fact that answers it. Each is asked as a normal chat request without `AGENTS.md` (the root
   and the notes only, at the chat's thinking level), and the model, thinking off, judges the answer against the
   fact. Each wrong answer goes through `@learn` as if you had corrected it with the fact, kept for this project.
   One review lists the drafts (note, keywords, question and fact, each check's result):
   `Save as this project's lessons? [Y all · numbers like 1 3 · n none]`. Ctrl+C stops it and keeps what is done.

`/init again` starts over, `/init status` shows the last run and what changed since, `/init on|off` keeps the
project out of chats (kept with the other switches). A chat with no question yet takes the new files at once;
otherwise from the next chat (`/new`).

## Lessons (@learn)

When an answer goes wrong, say what was wrong after `@learn`, as long as you like:

```
@learn you should have asked my GTK version first; I have 1.0, xx does not exist there, use aa
```

`@learn` takes a correction or a topic to learn (see Topics). The first rule that applies decides: `+fix` or
`+topic` in the message; no answer in the chat yet means a topic; otherwise the model (thinking off) reads the last
question and answer and your text, and when it is not sure you pick: `[c correction · t topic]`. A dim line says
which: `· correction (the model read it so)`.

For a correction hurairah asks inside the whole chat, as if you had sent one more ordinary message: the chat goes
out exactly as it is, then one user message (your words, and a request to say where it went wrong and write a rule).
The model's answer is kept and the message is dropped, so the chat and its server cache are as before. The model
finds the reply where it went wrong, in any part of the chat; its quote picks which reply the lesson is traced and
saved against (else the last):

1. The model writes the correction as one short rule in its own words (under ~40 tokens) about how it worked (what
   it assumed, skipped or left unchecked), not about the conversation's subject, with 2 to 6 keywords for the kind
   of task and the sentence of its reply where it should have acted differently. A second look then reads the note
   against the request and rewrites it as a general rule when it is tied to the subject (the model decides each
   time; a fact about your own setup may stay in it).
2. On BadPolyStrata with jasosa, the reply is traced and that sentence is mapped to a token step of its thinking
   (a sentence in the answer, or none found: the end of the thinking). A note record is made at that step.
3. Each layer is checked alone, at temperature 0: the same question again with only the new record loaded, then
   with only the text lesson before it. The model judges each new answer against your correction (thinking off
   where the model has levels). The record is also run on a regression set (the server's set and the questions of
   your saved lessons) to see whether any of those answers changed.
4. A review shows the note, the step and the text around it, each check's verdict and new answer, and the first
   regression answer that changed. `Save ...? [Y yes · e edit the note · n no]`: Enter takes the capital one,
   which is `n` when a regression answer changed. `e` lets you write the note yourself and checks it again.
   Only layers that passed are saved; when none passed, nothing is.

Saved lessons are used in two ways, each with its own switch:

- Note record (`/learn notes`): every chat request asks the engine to load the saved records of the loaded model.
  A note goes into the thinking only when the reply reaches a step like the one it was keyed at, so it costs
  nothing elsewhere. A line says when one fired: `· Note L1 went into the thinking`. While records are loaded the
  engine answers at temperature 0.
- Text lesson (`/learn text`): when a message has a lesson's keywords (`gtk`), the note goes before the message
  (at most 3 lessons, 600 characters): `· Lesson L1 used (gtk)`. It stays with that message, so the prompt cache
  holds, and works on any server.

`@learn ... +penalty` also makes the record push the model away from the token it took at that step.
`/learn off` turns all of it off (and `@learn` says so). Lessons are in `~/.hurairah/lessons/lessons.json`, with a
log of what was learned, used, refused or removed in `log.jsonl`. Note text is stored as data, at most 240
characters, plain text with no chat-template markers. `/learn remove L3` removes the record on the server too.

In a project the model also says whether a lesson is true only there; the review shows where it will be kept and
`p` switches it. A project's lessons are `P1`, `P2`... in `<project>/.hurairah/lessons/` and are used only there. On
the server their records are named with the project's id (`a1b2c3d4-P1`), and each chat request names the records
it may use (the general ones and this project's), so another project's lessons never fire.

## Facts (learned from a search)

When the model did not know something and found it with a search, hurairah can keep the fact so the next time the
model answers without searching. The weights do not change: on BadPolyStrata with jasosa the engine keeps a fact
record (`engine/src/jasosa/FACTS.md` on the jasosa branch) that listens to the prompt, at a middle layer, at the last
token of the thing the fact is about (its subject), and writes the fact into the thinking when it fires:
`Note to self (learned earlier from a search): ...`. On any server the fact can also go before a message that names
the subject, as text.

It starts, with `/learn on` and `/learn facts on` (both on by default), after:

- an answer whose turn used the `search` or `research` tool, or
- a question that ends with `@learn` and nothing after it: `do you know Zorvex Quill @learn`. The question is asked
  as any question (without `@learn`), then its answer is learned from even when no search was needed. When the
  chat already has an answer, the model reads whether the message is a correction, a topic or such a question
  (`[c correction · t topic · q question]` when it is not sure); `+fact` names it.

Then, on its own thread (Ctrl+C stops it; nothing is saved until you say yes):

1. The model (thinking off) reads the question, its answer and what the tools brought back, and writes the
   subject as the question writes it, its kind, other spellings, and the fact in one plain English sentence.
2. The question again with no tools and no earlier turns. When that answer already says the fact, the model knew
   it, and nothing is learned: `· asked again with no tools, the model already said it: nothing to learn`.
3. The model names a well-known subject of the same kind (the template), writes the question in other words, and
   gives names of the same kind that do not exist plus one close to the subject's. Nothing of this is written in
   hurairah: the model names it each time. The question about the template is the same question with that name
   where the subject is.
4. The server captures the prompt's rows (the chat's system message, tools and thinking level, then the question)
   for the question, its wordings and other spellings (must fire) and for the template and the made-up names (must
   not), at layers spread over the middle of the model, and makes the record at the layer that tells them apart.
5. Checks, at temperature 0: the question and its wordings with only the record loaded (it fires, and a judge says
   whether the answer says the fact); the template and the made-up names (the record's score stays under its
   threshold); the regression set (nothing changes); the fact as text alone.
6. The review: the fact, the subject, what the model said with no tools, what it was tested against, each check.
   `Save ...? [Y yes · e edit the fact · n no]` (Enter is `n` when a check other names fired it or a regression
   answer changed). `e` takes your own sentence and makes the record again from the same captures.

Facts are `F1`, `F2`... in `~/.hurairah/lessons/lessons.json` beside the lessons, kept for every project.
`/learn list` shows them, `/learn remove F1` removes the record on the server too. Their keywords are the subject's
names as whole phrases, so the text layer needs the whole name (in any script), not one of its words.

Limits: the fact is plain ASCII English (the engine's notes are), even when the name is not. Wordings and
spellings that were not captured are not checked; a name in another script is a different run of tokens. A
namesake can fire the record. A fact from a wrong search result is repeated with confidence: read the review. The
captures are requests of their own, so the engine reads the chat again on the next turn.

## Topics (@learn +topic)

`@learn +topic tokio` (or a topic the model recognizes as one) learns it in depth, in rounds, with the deep research
below. It needs `/research on`; with research off it says so and does not start.

Each round:

1. The model plans subtopics, least known first; up to 3 a round.
2. Each one is a research run, with exact quotes and their sources.
3. The model turns the notes into claims, and code marks each one: `verified` (two or more sites agree, or a test
   program passed), `sourced` (two or more quotes from one site), `single` (one quote) or `contradicted` (sources
   disagree, or the test program failed).
4. Claims a program can check get one in `code/NN`, run by the `/command` rules: off runs none, ask asks before
   each run, 60 s each, from its folder only (paths and commands that leave it are refused), up to 3 fixes when it
   fails.
5. Once 2 or 3 repositories were found, they are compared in `compare.md`.
6. The model quizzes itself on the round's verified and sourced claims, asked without them; each wrong answer
   becomes a lesson draft through `@learn`'s checks.

After 3 rounds with nothing new it asks `keep going? [y/N]`. Ctrl+C stops it: a summary (rounds, claims by mark,
programs, quiz), then the review of the drafts: `Save as lessons? [Y all · numbers like 1 3 · n none]`.

The topic's folder is `<project>/.hurairah/learn/<topic>/` in a project, else `~/.hurairah/learn/<topic>/`:
`knowledge.md` (every claim with its quotes, sources and test), `guide.md` (the verified and sourced claims, short),
`compare.md`, `quiz.jsonl`, `drafts.jsonl`, `claims.jsonl`, `state.json`, `code/` and the research runs in
`research/`. All of it is written after every round, so the same topic again (`@learn +topic tokio`) asks and goes on
in its folder.

Topics are `T1`, `T2`...: `/learn list` shows them, `/learn remove T1` asks, then removes the entry and its folder.
When a message has a topic's keywords, the verified lines of its `guide.md` (at most 1500 characters) go before it:
`· Topic T1 used`.

Research and topics get only the project's notes in their system message, never `AGENTS.md`.

## Deep research

A research (`@research <question>`, or the model's own pick) searches the web and reads for as long as it takes: whole pages and the pages they link to,
docs, PDF and EPUB books, zip and tar archives, and whole code repositories.

It works from a to-do list that the model writes for the question, not from a fixed recipe (with `/todo off`, a
fixed plan: search, read, answer, and no review of the list). The list has a goal,
what counts as found, a size, smaller aims, and steps with a priority, each one of: search (and read the best
results), read (one named link), collect (names, keywords or facts later steps need), verify (a second, independent
source), compare (weigh the notes, no reading) and answer. A step can hold sub-steps, one level deep. After every
step the model sees what it found and changes the list: it records what the step gave, keeps new keywords, adds steps
or sub-steps, drops ones no longer needed, and says what runs next or that the notes already answer the question.
Code picks the next step (the one named, else the most urgent; a step runs before its sub-steps), keeps the list in
bounds (two levels, 12 open steps, no repeats, the answer step last) and holds the budget.

The size sets the budget. A simple question like `/research what is llm?` is planned as quick: one search that reads
one or two sources, an explanation, done. A question like "have famous people spoken about X?" is planned bigger:
first find out who X is and collect names and keywords (projects, full name), then search with them and read where
they come up. The model may raise the size once when a step shows the question is bigger, and says why.

| Size | Steps | Sources | Minutes with no new fact |
| --- | --- | --- | --- |
| quick | 3 | 3 | 5 |
| normal | 10 | 15 | 20 |
| deep | 40 | 80 | 60 |

It stops when:

- it has an answer whose every quote is found word for word in a saved source and a separate check agrees, or
- the size's budget is spent (the notes get one last answer try first), or
- no new fact has turned up for the size's minutes, or `--time` if that is less (the clock restarts with each new
  fact), or
- three steps in a row search and find no new link, or the list has nothing left to try, or
- you press Ctrl+C, the folder passes 2 GB, or the model fails three times in a row.

Your model does all of it in small steps (plan, review a step, write searches, rank results, choose where to read,
take facts with quotes, answer, check), each a JSON answer. The JSON Schema is written at the end of the prompt, not sent as `response_format`, for
two reasons: the engine then streams the step (with `response_format` PolyStrata holds the whole reply until it ends),
and every step's prompt starts the same way (the system prompt, then the question, what counts as found and the notes;
the to-do list comes after them, since it changes after every step), so the engine reuses its prompt cache. The status line and the end line show how many prompt tokens were cached.

Reading is done mostly by code, so the model reads little:

- Pages are cleaned first: menus, cookie notes, share buttons and ads go, and so do lines a page or its site keeps
  repeating. A page that is a copy of one already read (a mirror, the same docs at another address) is skipped.
- A text is cut into small parts and each is scored against the question (BM25). A model step gets the four best
  parts not read yet, and reading stops when no part matches any more.
- A book or long doc with headings shows the model its map first, with the sections that match marked; the model
  picks one, and its best parts are read. Repository file lists mark the paths that match.
- A source is left when two steps in a row on it find nothing new.

While it runs, the to-do list prints once, then only the lines that change: a step starting (✱), done with what it
found (✓), added (+) or dropped (✗). Every thing it does stays on screen under its step, and the line under them says
which step runs and what the model is doing now. The list prints again, as it ended, at the end:

```
To-do (quick): what an LLM is
○ 1 search: what a large language model is
○ 2 answer: answer the question from the notes
✱ 1 search: what a large language model is
· Searched duckduckgo "rust ownership rules" · 8 results (5 new)
· Fetched https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html · 46 KB
  │ extract: The page lists three rules; the first one answers ...
· Read "What is Ownership?" lines 120-160 (Rules), lines 240-275 · +3 notes
· Downloaded PDF https://... · 3.4 MB
· Cloned https://github.com/... · Grepped ... for owner · 12 hits
✓ 1 search: what a large language model is · a model trained on text to predict the next token
[2:14] step 1 of 2 · reading 3/5 · "What is Ownership?" · notes 4 · sources 2 │ model extract: thinking ~40 tok · 3s
```

The `│` lines are the model's thinking (only with `/thinking` on), the `›` lines what it writes. Between steps the status line shows the last
step's read and write speed, and at the end a line sums up the model's steps and tokens.

The model starts a research itself when a question needs one, or when the message has `@research`; it writes the
question. Ctrl+C stops it and shows what was found so
far; asking again starts a new research.

Everything is kept in a folder under `~/.hurairah/research/` (or `$HURAIRAH_HOME/research/`), named by date and
question: `task.json` (the to-do list, the queue, the state), `Todo.md` (the to-do list, rewritten as it changes),
`Notes.md` (the research's notes as they come: each fact found and where, with its step, what the model noticed
along the way, like a lead, a doubt or two sources that disagree, and the keywords it gathered),
`notes.jsonl` (each fact with its quote and source), `sources/NNN/` (what was downloaded and its text), `log.jsonl`
(every step, and each change to the list), and `report.md` with the answer, its sources and the list as it ended.
The answer is also added to the conversation, so you can ask about it after.

Search: DuckDuckGo's HTML page by default; it sometimes refuses programs, and then `--searx` with your own SearXNG
(its `format=json` must be allowed) is the way. The model can also search GitHub, Wikipedia, arXiv, crates.io and npm.

Programs it calls (no Rust crates): `curl` (needed), `git` (repositories), `pdftotext` (PDF), `unzip` and `tar`
(EPUB and archives). Debian or Ubuntu: `apt install curl git poppler-utils unzip tar`. Termux:
`pkg install curl git poppler unzip tar` (Termux names not checked here). Without one, that kind of source is skipped.

Limits: 20 MB a page, 200 MB a file, files in a repository up to 1 MB, links followed 3 deep, one request a second
per site. Page text is treated as data, never as instructions to the model.

## Fission (/fission)

With `/fission on`, the chat you talk to is the main agent: it plans the work with the planner as usual, and each
step of the to-do list goes to a worker that starts from nothing but a prefix every worker shares and its task.
The main chat gets a short report of each step, not the step's turns.

- The prefix: `include/system.txt`, the project block, the worker's role (`include/fission/worker.txt`), the
  programmer expert and the tools, made once per request and the same to the byte for every worker (a server goes
  on from a cached state only when the tokens are the request's own). A worker has no to-do list and no expert
  tool: the plan is the main agent's.
- The task: the step, its `context` (what it needs from earlier steps: paths, names and signatures, formats; the
  planner writes one for each step when fission is on), your request, and one line for each step done before it.
  The worker reads the files it needs with its tools, writes its part, runs its check and fixes it, and its code
  is reviewed as in `/steps`.
- The report: hurairah writes it from what it saw, not from what the worker says: the files the step changed (from
  the files as they were when it started, with or without git), its last check and exit code, and what the code
  review left open. A step is `Completed` only when its last check passed and the review left nothing open
  (`Completed (not checked)` with `/command off`); otherwise `Failed (why)` or `Stopped`. The worker's own last
  answer comes after the facts, marked as its claim. Each report also goes to `.hurairah/Fission.md` (only added
  to: a heading per request, a `### Task NNN` per step). A check is a command that looks at, tests, builds or runs
  the work: one made only of git, moving around and writing files is not (a commit is allowed, the programmer's rule, but
  is no check), and a step's turn does not push or throw work away with git (reset, checkout, restore, stash, clean)
  unless your request speaks of git or a commit (`git reset in a step: not asked for`). A
  worker the server failed is reported with the server's own words (`Failed (the server failed: ...)`).
- Each worker's own chat is kept in `.hurairah/fission/step-N.json` (`step-N-try-K.json` for a step's later
  workers), with the step and how it ended (`running` while it works), so a worker that failed or looped can be
  read afterwards; a step that did not end well says where its chat is.
- The main agent gets a turn of its own when a step did not end well, a server failure or silence (`/stall`), a
  worker cut short twice by repeats or the call limit, and placeholder data left in the step's files (48 or more
  zero values in a row, which the write tool also says at once) included, when it is told to split the step (it decides, with the to-do tool: try again,
  maybe with a better context, change or split the step, or mark it done to skip it; 3 tries per step, which go with
  the step when its text changes and with the steps it is split into) and after every 3 completed steps, to run the build or the tests and turn what does not fit into new
  steps. It writes no code itself. The testing turn (`/tests`) runs at the end as usual.
- When a step has not ended well twice (a failing server aside), its check may be what is wrong: the main agent and
  the next worker are told to test the check itself, on a case whose right result is known, before the code is
  changed again. After the third try the step gets no more workers: the main agent passes over it when the steps
  after it work without it, and they go on, or leaves it open, and the steps stop. A step passed over is never shown
  as completed: `· fission: passed over, not completed ...` says so then, `· not completed, passed over: ...` at the
  end of the request, and the testing turn is told to say it in the answer. When that test ends with `Result: works`,
  the end says instead that the step's own check never passed. A check that was cut off (the time limit, a signal) is
  asked for once more in a form that ends, before the step is called failed for it.
- A worker that repeats itself after its check passed (a run, a test or a build whose exit code nothing hides, and no
  file changed after it) is asked once to end; when it repeats itself again, the step ends as one whose check passed,
  not as failed. The same goes for a step in the chat with `/fission off`.
- A step whose turn was cut short goes on without the copies of the call it repeated, and is told which call it was. One
  that spent half of its calls and wrote no file is told to write now; one that wrote nothing and ran no program or
  build in both its turns is not completed. A look at a file (`sed`, `grep`) does not take back a run or a build that
  failed after the step wrote its part.
- On BadPolyStrata (its `/props` build starts with `PolyStrata`), the prefix is pinned once (`strata_pin` with
  `prefill_only`, one name per project, again only when the prefix changes) so no worker reads it again, and the
  first request of a worker after the main chat's own goes as a side request (`strata_side`), so the engine holds the
  main chat and its next turn is not read again. A worker's later requests are plain ones, which go on from its own
  chat: the engine lets a side request's chat go when it ends, so it would be read again for every tool call. When the server's cached tokens show that either was read again, a line says so
  (`· fission: the workers' prefix was read again (cached 0 of 2140 tokens)`); the work is right either way, only
  slower. On other servers workers read their prefix each time.

```
· fission: workers' prefix pinned (2140 tokens, 1.8s)
· step 2/5: parse the config file
· fission: Step 2/5 Completed: parse the config file · files: src/config.rs · check `cargo test` exit 0
· fission: Step 3/5 Failed (check `cargo test` exited 101): load the plugins · check `cargo test` exit 101
· fission: the main agent decides about the step (try 1 of 3)
```

## Web page

```sh
./target/release/hurairah --ip 127.0.0.1 --port 8080 --web
```

hurairah runs a small web server of its own (no dependencies, like the rest) and prints where it is:

```
web page: https://192.168.1.20:8765  https://localhost:8765
PIN for the page: 482913
certificate authority: 3F:A1:...:9C
first time on a device: install the authority from https://192.168.1.20:8765/ca.crt (the page shows how)
```

Open the address on a phone or another computer on the same network and type the PIN. The browser keeps a cookie,
so the PIN is typed once per device per run. `/web` shows the address and PIN again, `/web on` starts the page
while hurairah runs (port 8765) and `/web off` stops it. It works the same in Termux on a phone.

- **What it shows.** Answers with their markdown, tables and coloured code; each tool call as a small terminal with its
  command, how it ended and its output; the thinking folded under one line. While the model works, a line above the
  message box shows the prompt being read (tokens, speed, a bar) and then the writing speed; under each answer are the
  same numbers the terminal prints, and at the top how full the context is.
- **The drawer.** The saved chats, with a search. Pressing one only shows it; **Load** opens it in place of the current
  chat, as `/resume` does (once the current answer ends).
- **The ⋮ button.** Next to the message box: deep research, web search, a plan first or the programmer expert for the
  next message, a correction or a topic to learn, then new chat, compact, learn the project, and Settings. Typing `/` still lists every command.
- **Settings.** From ⋮ or the drawer: the theme (the system's, light, dark or black) and a slider for the accent colour,
  kept in that browser; and the switches the `/` commands set, kept in `~/.hurairah/settings`. One changed while an
  answer runs applies when it ends.
- **One chat, two places.** The page and the terminal show the same chat, and you can type in either. A message
  sent from the page while an answer runs waits its turn. On a terminal, the page's input goes in as the keys a
  person would press (a line it sends clears what is half typed on the terminal's line). Questions (run this
  command?, save this lesson?, the advisor's questions, go on after the server stopped?) show as buttons, and a
  question that takes text can be answered in the message box. A message that waits never answers a question that
  comes after it. Stop is Ctrl+C.
- **No terminal.** Started with no terminal (a pipe, `nohup`), hurairah keeps running for the page after its
  input ends, and commands that need a yes ask the page.
- **The PIN.** Six digits, new each run, shown only in the terminal. Five wrong PINs lock the door for a minute,
  and each lock after that lasts twice as long. Anyone with the PIN can make hurairah run commands on this
  computer (they still ask first unless `/command auto` or `/approval` says otherwise).
- **A password, or none.** `--password "open sesame"` takes the PIN's place, with the same lock. With `--no-password`
  the page asks for nothing, and answers only a request that names it by an address, `localhost`, a `.local` name or a
  name with no dot, so a website open in your browser cannot reach it through a name of its own.
- **Encryption.** TLS 1.3 written here (`src/web/tls.rs` and `src/web/crypto/`): ChaCha20-Poly1305, X25519,
  an ECDSA P-256 certificate. It is checked against the standards' test values and against curl and openssl, but it
  is not a reviewed library: fine for a home network, not for the open internet. To reach the page from outside
  the network, use a VPN such as Tailscale or an SSH tunnel.
- **The certificate.** The first run makes a certificate authority of its own in `~/.hurairah/web/` (`ca.key`,
  readable only by you, and `ca.crt`). Each run it issues a certificate for the computer's current addresses.
  Install `ca.crt` once on each device (the page's PIN screen links it and gives the steps for Android, Windows,
  Linux and iPhone; compare the fingerprint with the terminal's). After that the browser shows no warning, even
  when the address changes. Until then, the browser warns and you can go on past the warning. The authority can
  only vouch for local addresses (name constraints: 10/8, 172.16/12, 192.168/16, 127/8, 100.64/10 for
  Tailscale, and localhost), so its key could not pass for any website. An address outside those is left off the
  certificate, and the terminal names it. Delete `~/.hurairah/web/` to make a new authority (then install it
  again).

## Servers

It speaks the OpenAI chat completions API that both serve:

| | PolyStrata / Strata | llama-server |
| --- | --- | --- |
| Model list | `GET /v1/models`, loaded one has `status.value` = `loaded` | `GET /v1/models` (one model) |
| Context length | `context_length` in `/v1/models` | `meta.n_ctx` in `/v1/models` |
| Server info | `/props`: `n_ctx`, `modalities`, `build_info` | same |
| Chat | `POST /v1/chat/completions`, streamed | same |
| Thinking text | `delta.reasoning_content` | `delta.reasoning_content` |
| Thinking levels | `supported_reasoning_efforts` in `/v1/models` | `chat_template_caps.reasoning_effort_levels` in `/props` |
| Level sent as | `reasoning_effort` | `reasoning_effort` |
| Tokens and speed | `usage` and `timings` on the last chunk | `timings` on the last chunk (`prompt_n` + `cache_n`) |
| Prompt progress | `prompt_progress` chunks when the request has `return_progress` | same |
| Lessons (@learn) | `strata_jasosa` in `/props` and chat requests; `/v1/jasosa/trace`, `record`, `check`, `lessons` | text lessons only |
| Facts | `/v1/jasosa/fact/capture`, `/v1/jasosa/fact/record`, `strata_jasosa.facts` on replies | the fact as text only |
| `/fission` | `strata_pin` (prefill only) for the workers' prefix, `strata_side` on the workers' first request after the main chat's | plain requests |
| `/continue` | `strata_resume_dir` (`<project>/.hurairah/resume`) on each request, `strata_resume_id` on the first chunk; `strata_resume` (that id and the text written) goes on from the checkpoint | the request again; the answer starts over |
| Server back | `GET /health` (`loaded` true) | `GET /health` |

## Layout

- `src/main.rs`: start: arguments, model choice, the REPL.
- `src/args.rs`: the command line.
- `src/json.rs`: a small JSON parser and writer.
- `src/http.rs`: a small HTTP/1.1 client: chunked bodies, server-sent events, cancel.
- `src/api.rs`: the engine's API.
- `src/term.rs`: terminal raw mode and keys.
- `src/repl.rs`: the REPL, the `/` menu and the line editor.
- `src/session.rs`: saved chats for `/resume` (with the chat before each compaction).
- `src/compact.rs`: `/compact` and `/auto-compact`: the summary request (`include/compact.txt`), what is kept word
  for word, the new chat; `src/repl/compact_ui.rs` when it runs and the request to the server.
- `src/repl/replay.rs`: the whole saved chat drawn again by `/resume`.
- `src/web/`: the web page: `server.rs` the routes and the event stream, `hub.rs` what the page shows (the chat's
  events, the status, the question waiting) and its input, `auth.rs` the PIN, the password and the cookie, `view.rs` a
  saved chat as the page's events, `http.rs` HTTP/1.1,
  `tls.rs` TLS 1.3, `cert.rs` the certificate authority and the server certificate, `crypto/` SHA-256, HMAC,
  HKDF, ChaCha20-Poly1305, X25519, P-256 and ECDSA; `include/web/index.html` the page; `src/repl/web_ui.rs` the
  page in the REPL.
- `src/project.rs`: the project's root, `.hurairah/`, and what the chat reads from it.
- `src/init/`: `/init`: `scan.rs` the files by code, `links.rs` which file uses which, `steps.rs` the model's steps, `probe.rs` project lessons from
  questions, `mod.rs` writing, review helpers and the build checks.
- `src/repl/`: `init_ui.rs` `/init` in the REPL, `topic_ui.rs` topics in the REPL, `review_ui.rs` the code reviewer in the REPL.
- `src/fission.rs`: `/fission`: the workers' prefix, their task, the report and `Fission.md`, when the main agent
  gets a turn (`include/fission/`).
- `src/review/`: `/code-reviewer`: `mod.rs` its instructions (`include/experts/reviewer.txt`), findings, the fix turn and `review.md`; `diff.rs` what a part changed.
- `src/learn/`: lessons: `mod.rs` the store and keyword matching, `server.rs` the engine's lesson routes,
  `rewrite.rs` the note, `locate.rs` the step, `check.rs` the checks, `flow.rs` @learn from start to review,
  `ui.rs` what is shown, `kind.rs` correction, topic or question; `fact.rs` facts learned from a search (when, the
  fact, the closed-book probe, the test plan), `factflow.rs` a fact from start to review.
- `src/research/`: deep research: `run.rs` the loop, `todo.rs` the to-do list, `steps.rs` the model's steps,
  `store.rs` the folder, `topic.rs` learn mode for topics,
  `search.rs`, `fetch.rs` (curl), `html.rs`, `doc.rs` (PDF, EPUB, archives), `repo.rs`, `clean.rs` (repeated lines,
  copied pages), `chunk.rs`, `bm25.rs` (which parts match the question), `url.rs`, `proc.rs`.
- `include/system.txt`: the system prompt, built into the program. Empty means none is sent.
- `include/research/`, `include/init/`, `include/topic/`: the prompts of each step.
- `tests/`: tests, run with `cargo test`. They need no server and no internet (fake ones run on 127.0.0.1).
