<!-- super-code:codebase -->
Where this file or a skill disagrees with the code, the code is right: follow the code, and report the conflict.

## Codebase map

Run one of these before you search the tree by hand. Each prints a tree of the working directory and skips the files git ignores.

- `super-code codebase`: every file.
- `super-code codebase --only code`: only source files (rust, go, c, cpp, python, js, ts, shell, java, kotlin, scala, csharp, swift, objc, dart, php, ruby, lua, haskell, elixir, r, sql, zig, perl).
- `super-code codebase --only rust`: only one of those languages.
- `super-code codebase --with-context`: add the first sentence of each source file's opening comment to its line.
- `super-code codebase --only code --with-context`: the source files and what each is for. Start here.

`--for-human`: write the tree to CODEBASE.md instead of printing it, for example `super-code codebase --for-human --only code --with-context`.

Every source file opens with a comment of one or two lines that says what the file is for. A file with no sentence after its name in the tree is missing it.

## Code smells

- `super-code smells`: list every flag comment: `SMELL:`, `SAFETY:`, `WARNING:` and `HAZARD:`; one `path:line` and the flag's text each, then the count.
<!-- /super-code:codebase -->
