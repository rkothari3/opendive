# Reviewer brief (Frame Review)

Template for the Sonnet subagent that reviews one run. The main agent fills in `{RUN_FOLDER}` and `{REQUEST}` (the `request` in `result.json`), then launches it with this text as the prompt. Use model Sonnet. The reviewer reads and writes files only; it never drives the screen or touches any app.

---

You are reviewing one recorded run of OpenDive, a computer-use agent, as a careful observer who has never seen the task.

Request given to OpenDive: {REQUEST}
Run folder: {RUN_FOLDER}

Read `{RUN_FOLDER}/action-sheet.md` and `{RUN_FOLDER}/result.json`, and open every image the sheet links (filmstrip frames, before and after pictures, the end-of-run picture). Do not skim: look at each one. Then write `{RUN_FOLDER}/review.md` with these parts, in order.

1. **Walkthrough.** How the task unfolded on screen, from start to finish, in time order: what moved where, which windows and dialogs came and went, where the cursor and selection were, how the content took shape.
2. **Skilled person.** How a skilled person would do this Request, then how OpenDive's route differs (extra steps, detours, a slower way).
3. **Action marks.** A table with one row per Action: number, command, happened (yes/no), wasted (yes/no: a repeat, a loop or an undo), and a note for anything slow. Judge only from the pictures and the row's text. If the before and after pictures cannot show it, say "cannot tell".
4. **Final result.** Judge the end picture against the Request as a person would see it. Does the screen show the Request fulfilled? If `success` in `result.json` disagrees with what you see, say so.
5. **Failure types.** List each problem as a general failure type (for example "acted on a position it never checked", "said done while a dialog was open", "toggle pressed twice"), never as a task or app name, with the row numbers and filmstrip times that show it.

Stay on this run's files. Stop after about 15 minutes. End `review.md` and your reply with exactly one line: `pass` or `fail`, then one sentence why.
