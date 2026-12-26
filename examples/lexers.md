# ada-parse's lexers

One fenced snippet for each language ada highlights with a lexer of its own, so you can check them all in one place (`ada examples/lexers.md`). Where a language has regexes (literals, or strings a regex call takes), its snippet holds one, read as that language's regex engine reads it.

## 6502 Assembly

```asm6502
; ca65's syntax
	.setcpu	"65C02"
	.segment "CODE"
.proc	clear
	lda	#<buffer
	sta	ptr
	lda	#>buffer
	sta	ptr+1
	ldy	#0
@loop:	lda	#$20		; a blank
	sta	(ptr),y
	iny
	bne	@loop
:	dex
	bne	:-
	rts
.endproc
_clear := clear

; DASM's: labels in the first column, `*` the location counter
	processor 6502
	org	$f000
Start	sei
	ldx	#%11111111
	txs
	jmp	*

// Kick Assembler's: `!` labels, a macro's call
BasicUpstart2(main)
main:	ldx	#0
!loop:	lda	#$20		// a blank
	sta	$0400,x
	inx
	bne	!loop-
```

## 68k Assembly

```m68k
; vasm's and Devpac's syntax: labels in the first column, a comment field without a mark
	section	code,code_c
	xdef	_start
_start	move.l	4.w,a6			exec base
	lea	$dff000,a5
	movem.l	d0-d7/a0-a6,-(sp)
.loop	move.w	(a0,d1.w*2),d2
	dbra	d0,.loop
1$	btst	#6,$bfe001
	bne.s	1$
	movem.l	(sp)+,d0-d7/a0-a6
	rts
* a table
table	dc.w	$0100,%0101,'AB'
	even

| GAS's, MIT's operands (linux's)
	.text
	jbsr	sys_fork
	movel	%a1,%sp@-
	lea	%sp@(24),%sp
```

## ARM Assembly

```armasm
// AArch64, GAS's syntax
#include "asmdefs.h"

	.text
	.p2align 4
	.global	copy_tail
	.type	copy_tail, %function
copy_tail:
	stp	x29, x30, [sp, #-16]!	// a frame
	ld1	{v0.16b, v1.16b}, [x1], #32
	adrp	x2, table
	add	x2, x2, :lo12:table
1:	subs	x3, x3, #1
	b.ne	1b
	msr	tpidr_el0, x2
	ldp	x29, x30, [sp], #16
	ret
	.size	copy_tail, .-copy_tail

	.macro	push2 a, b
	stp	\a, \b, [sp, #-16]!
	.endm

@ ARM32, Thumb-2
	.syntax unified
	.thumb
f:	push	{r4-r7, lr}
	ldr	r0, =0x12345678
	addeq	r0, r0, r1, lsl #2
	bx	lr
```

## AWK

```awk
#!/usr/bin/gawk -f
# requests and bytes by path, from an access log
BEGIN {
    FS = "[ \"]+"
    printf "%-30s %8s %10s\n", "path", "hits", "KiB"
}

$7 !~ /\.(css|js|png)$/ && $9 ~ "^[23][0-9][0-9]$" {
    sub(/\?.*/, "", $7)
    hits[$7]++
    bytes[$7] += $10 / 1024
}

function top(counts, n,    k, best) {
    for (k in counts)
        if (counts[k] > counts[best] || best == "") best = k
    return n > 0 ? best : ""
}

END {
    while ((path = top(hits, 5 - shown++)) != "") {
        printf "%-30s %8d %10.1f\n", path, hits[path], bytes[path] | "sort -k2nr"
        delete hits[path]
    }
    close("sort -k2nr")
}
```

## Bash

```bash
#!/usr/bin/env bash
# rebuild and print every snippet
set -euo pipefail

readonly root="${1:-$PWD}"
declare -A seen=()
count=0

render() {
    local file=$1 width=${2:-100}
    ada -p -w "$width" "$file" | tail -n +2
}

for f in "$root"/examples/*.md; do
    [[ -f $f && ! ${seen[$f]+x} ]] || continue
    seen[$f]=1
    (( count += 1 ))
    printf '%s: %d lines\n' "${f##*/}" "$(wc -l < "$f")"
done

cat <<EOF > /dev/stderr
rendered $count files at $(date +%H:%M), exit ${?}
EOF
case $count in 0) exit 1 ;; *) echo "done" ;; esac
```

## Batch File

```bat
@echo off
rem Builds every project under src (a comment, its parens too)
setlocal EnableDelayedExpansion
cd /d "%~dp0" || exit /b 1
if /i not "%1"=="" (set "TARGET=%~1") else set TARGET=all
for /f "tokens=*" %%p in ('dir /b /ad src ^| findstr /v "^_"') do (
    call :build "%%~p" && set /a ok+=1
)
echo Built !ok! of %TARGET% at %TIME:~0,5% > build.log 2>&1
goto :eof

:build  the project in %1
pushd src\%~1 & nmake /nologo %TARGET% & popd
exit /b %ERRORLEVEL%
```

## C

```c
#include <regex.h>
#include <stdio.h>
#include <stdlib.h>

#define MAX_LINE 4096
#ifdef DEBUG
#  define LOG(...) fprintf(stderr, __VA_ARGS__)
#endif

/* a line read from a file */
typedef struct line {
    char text[MAX_LINE];
    size_t len;
} line_t;

static int count_words(const char *s) {
    int n = 0;
    for (; *s != '\0'; s++)
        if (*s == ' ' || *s == '\t') n++;
    return n + 1;
}

int main(void) {
    double ratio = 2.5e3; unsigned mask = 0xFFu;
    regex_t pair;
    if (regcomp(&pair, "^([a-z_]+)[[:space:]]*=[[:space:]]*([0-9]{1,3}|\"[^\"]*\")$", REG_EXTENDED))
        return EXIT_FAILURE;
    printf("%d words, ratio %.2f\n", count_words("a b c"), ratio);
    return mask > 0 ? EXIT_SUCCESS : EXIT_FAILURE;
}
```

## C#

```cs
using System;
using System.Linq;
using System.Text.RegularExpressions;

namespace Ada.Demo;

/// <summary>A note with a title.</summary>
[Serializable]
public record Note(string Title, int Words = 0)
{
    public required string Path { get; init; }
}

public static class Program
{
    private const double Ratio = 2.5e3;
    private static readonly Regex Dated = new Regex(@"^(?<date>\d{4}-\d{2}-\d{2})_(?<slug>[\w-]+?)(?:\.draft)?\.md$");

    public static async Task<int> Main(string[] args)
    {
        var notes = new List<Note> { new("ada", 1_000) { Path = "a.md" } };
        foreach (var n in notes.Where(n => n.Words > 0 && !Regex.IsMatch(n.Title, @"^\s*(?:TODO|WIP)\b")))
        {
            Console.WriteLine($"{n.Title}: {n.Words / Ratio:F2}\t");
        }
        var json = $$"""
            { "title": "{{notes[0].Title}}", "raw": "C:\notes" }
            """;
        var renamed = notes[0] with { Title = "bat" };
        string size = renamed.Words switch
        {
            0 => "empty",
            > 0 and < 100 => "short",
            _ => "long",
        };
        if (args is [var first, ..] && first is not null) await Task.Delay(0x10);
        int? maybe = null;
        return maybe ?? 0; // done
    }
}
```

## C++

```cpp
#include <iostream>
#include <regex>
#include <vector>
#define SQUARE(x) ((x) * (x))

namespace ada {

/// A span over a line.
template <typename T>
class Span final : public Base {
public:
    explicit Span(T start, T end) noexcept : start_{start}, end_{end} {}
    [[nodiscard]] constexpr T len() const { return end_ - start_; }
    virtual ~Span() = default;

private:
    T start_, end_;
};

}  // namespace ada

int main(int argc, char** argv) {
    std::vector<ada::Span<int>> spans{{0, 4}, {4, 9}};
    auto ratio = 2.5 * 1e3 + 0x1Fu + 'a';
    for (const auto& s : spans) std::cout << "len: " << s.len() << '\n';
    const char* raw = R"(raw "string")";
    static const std::regex pair(R"re(^(\w+)\s*=\s*"([^"\\]*)"(?=\s*(?:#|$)))re");
    if (std::regex_search(argv[0], std::regex("\\b(?:TODO|FIXME)\\b:?", std::regex::icase))) return 1;
    return argc > 1 ? EXIT_SUCCESS : static_cast<int>(ratio);
}
```

## Clojure

```clj
(ns ada.demo
  (:require [clojure.string :as str])
  (:import (java.time Instant)))

(def ^:private ratio 2.5)
(def ^:dynamic *limit* 0x10)

(defprotocol Counted (word-count [this]))

(defrecord Note [title words]
  Counted
  (word-count [_] words))

(defn count-words
  "Counts the words in `text`."
  [text & {:keys [limit] :or {limit *limit*}}]
  (min limit (count (re-seq #"\w+" text))))

(defmacro unless [test & body]
  `(if (not ~test) (do ~@body)))

(if-some [[_ first-name last-name] (re-matches #"(\p{Lu}\w+)\s+(?:[A-Z]\.\s)?(\w+)" "Ada Lovelace")]
  (println first-name last-name)          ;; matching case
  (println "Unparsable name"))            ;; nil case

(->> [1 2 3 nil true :kw \a 1/3 2.5M 1e3 36rZZ]
     (filter some?)
     (map #(vector % (type %)))
     (into {}))
#_(println "ignored form")
```

## CMake

```cmake
cmake_minimum_required(VERSION 3.16)
project(demo LANGUAGES CXX)

#[[ A bracket comment,
    over lines. ]]
option(DEMO_TESTS "Build the tests" ON)
set(DEMO_FLAGS -Wall -Wextra CACHE STRING "Compiler flags")

function(demo_add name)
  add_library(${name} STATIC ${ARGN})
  target_compile_options(${name} PRIVATE
    $<$<CXX_COMPILER_ID:GNU,Clang>:${DEMO_FLAGS}>)
endfunction()

foreach(src IN LISTS DEMO_SOURCES)
  if(NOT EXISTS "${src}" OR src MATCHES [[\.tmp$]])
    message(WARNING "skipping ${src}: $ENV{HOME}\n")
    continue()
  endif()
endforeach()

if(CMAKE_CXX_COMPILER_VERSION MATCHES [=[^([0-9]+)\.([0-9]+)(\.[0-9]+)?(-[^ ]+|)$]=])
  set(DEMO_COMPILER_MAJOR ${CMAKE_MATCH_1})
endif()
string(REGEX REPLACE "^v?([0-9]+)\\..*$" "\\1" DEMO_MAJOR "${DEMO_VERSION}")

install(TARGETS demo RUNTIME DESTINATION bin) # trailing
```

## CMakeCache

```cmakecache
# This is the CMakeCache file.
# KEY:TYPE=VALUE

//Path to a program.
CMAKE_AR:FILEPATH=/usr/bin/ar

//Choose the type of build.
CMAKE_BUILD_TYPE:STRING=Release
DEMO_TESTS:BOOL=ON
CMAKE_CACHEFILE_DIR:INTERNAL=/home/me/demo/build
```

## CMake C Header

```h.in
/* config.h.in: @PROJECT_NAME@ ${PROJECT_VERSION}, mail me@example.com */
#ifndef CONFIG_H
#define CONFIG_H
#cmakedefine HAVE_UNISTD_H 1
#cmakedefine01 ENABLE_TESTS
#define DEMO_VERSION "@PROJECT_VERSION@"
#define DEMO_PREFIX "${CMAKE_INSTALL_PREFIX}"
static const int demo_level = @DEMO_LEVEL@;
#endif
```

## Crontab

```crontab
# m h dom mon dow command
SHELL=/bin/bash
MAILTO=ops@example.com
*/15 * * * * /usr/local/bin/sync.sh > /dev/null 2>&1
30 2 1-7 * mon tar -czf "/backup/$(date +%F).tgz" /srv  # TODO: rotate
0 9-17/2 * Jan,Jul 1-5 curl -fsS https://example.com/ping
@reboot sleep 30 && /opt/app/start.sh
```

## CSS

```css
/* ada's site */
@import url("fonts.css");
@media (prefers-color-scheme: dark) and (min-width: 40em) {
  :root { --bg: #282828; --fg: rgb(235 219 178 / 0.9); }
}

body > main .note:not(.draft)::before,
a[href^="https://"]:hover {
  color: var(--fg, #ebdbb2);
  margin: 0 auto 2.5rem;
  font: italic 1.2em/1.5 "Iosevka", monospace !important;
  transition: opacity 250ms ease-in-out;
  content: "\201C";
}

@layer components {
  .card { padding: clamp(1rem, 2vw, 2rem); &:hover { color: oklch(70% 0.1 200) } }
}

@keyframes fade { from { opacity: 0 } to { opacity: 1e0 } }
```

## Diff

```diff
diff --git a/ada-parse/src/lisp/words.rs b/ada-parse/src/lisp/words.rs
index 4f60163..137610d 100644
--- a/ada-parse/src/lisp/words.rs
+++ b/ada-parse/src/lisp/words.rs
@@ -96,6 +96,10 @@ const SCHEME_HEAD: u32 = 31 << 18;
 /// A Scheme or Racket procedure of the standard libraries.
 pub(super) const S_BUILTIN: u32 = 1 << 23;
-const SCHEME_IDENT: u32 = 3 << 24;
+const SCHEME_IDENT: u32 = 3 << 24;
+/// Clojure's heads.
+pub(super) const C_CONDITIONAL: u32 = 1 << 26;
\ No newline at end of file
```

## Dockerfile

```dockerfile
# syntax=docker/dockerfile:1
ARG RUST_VERSION=1.91
FROM rust:${RUST_VERSION}-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY --chown=1000:1000 . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release && strip target/release/ada

FROM debian:bookworm-slim
LABEL org.opencontainers.image.title="ada" version="1.0"
ENV TERM=xterm-256color LANG=C.UTF-8
COPY --from=build /src/target/release/ada /usr/local/bin/ada
COPY <<EOF /etc/ada/config.toml
theme = "gruvbox-dark"
EOF
RUN <<EOF
if [ -x /usr/local/bin/ada ]; then
  echo "ada $(ada --version)" > /etc/motd
fi
EOF
EXPOSE 8080/tcp
HEALTHCHECK --interval=30s CMD ["ada", "--version"]
USER 1000
ENTRYPOINT ["ada"]
CMD ["--help"]
```

## DotENV

```dotenv
# local development
export ADA_THEME=gruvbox-dark
ADA_WIDTH=100
RATIO=2.5
DATABASE_URL="postgres://ada:secret@localhost:5432/notes?sslmode=disable"
GREETING='single quoted $NOT_EXPANDED'
HOME_NOTES="${HOME}/notes/$USER"
EMPTY=
MULTI="line one\nline two"   # trailing comment
```

## Emacs Lisp

```elisp
;;; ada-mode.el --- view markdown with ada  -*- lexical-binding: t; -*-

(defgroup ada nil "Viewing markdown with ada." :group 'tools)

(defcustom ada-width 100
  "Print width."
  :type 'integer)

(defvar ada--ratio 2.5)

(defun ada-print (file)
  "Print FILE with ada."
  (interactive "fFile: ")
  (let ((buf (get-buffer-create "*ada*")))
    (with-current-buffer buf
      (erase-buffer)
      (call-process "ada" nil t nil "-p" "-w" (number-to-string ada-width) file)
      (when (eq (char-after (point-min)) ?\n)
        (message "starts with %c and %c" ?a ?\C-x)))
    (pop-to-buffer buf)))

(define-key global-map (kbd "C-c a") #'ada-print)
(provide 'ada-mode)
```

## fstab

```fstab
# <file system>  <dir>   <type>  <options>          <dump> <pass>
UUID=ad252f43-ade0-4506-a583-d6d5cb53f5c2  /      ext4  rw,relatime        0 1
/dev/nvme0n1p1                             /boot  vfat  rw,fmask=0077      0 2
server:/export                             /nfs   nfs4  _netdev,x-systemd  0 0
```

## pkg-config

```pkgconfig
prefix=/usr
libdir=${prefix}/lib
includedir=${prefix}/include

Name: libpng
Description: Loads and saves PNG files # a comment
Version: 1.6.44
Requires.private: zlib >= 1.2.13
Libs: -L${libdir} -lpng16
Libs.private: -lm -lz
Cflags: -I${includedir}/libpng16
```

## Git Attributes

```gitattributes
# line endings and diffs
* text=auto eol=lf
*.rs diff=rust
*.png binary
*.bin -text -diff
assets/*.bin filter=lfs diff=lfs merge=lfs -text
CHANGELOG.md merge=union
[attr]generated -diff linguist-generated=true
site/data/*.json generated
```

## Git Config

```gitconfig
# ~/.gitconfig
[user]
    name = Ada Lovelace
    email = ada@example.com
[core]
    editor = nvim
    pager = ada -F
    autocrlf = false
[alias]
    co = checkout
    lg = log --graph --oneline --abbrev-commit
    recent = "!f() { git for-each-ref --sort=-committerdate --format='%(refname:short)' refs/heads; }; f | head -n 10"
[remote "origin"]
    url = https://example.com/ada.git
    fetch = +refs/heads/*:refs/remotes/origin/*
[color "diff"]
    meta = 11
    old = red bold
    new = "#00ff00" bold
[includeIf "gitdir:~/work/"]
    path = ~/.gitconfig-work
```

## Git Ignore

```gitignore
# build output
/target/
**/*.rs.bk
*.log
!important.log
fuzz/corpus/**
vault-docs
.DS_Store
\#escaped-hash.txt
doc/[a-z]*.html
```

## Git Link

No fence token reaches this lexer yet (`.git` shows unhighlighted); a worktree's or submodule's `.git` file does: `ada path/to/worktree/.git`.

```.git
gitdir: ../.git/worktrees/ada-md-secondary
```

## Git Mailmap

```mailmap
# canonical names
Adrian Papari <junkdog@angelhill.net>
Adrian Papari <junkdog@angelhill.net> <adrian@old-laptop.local>
Ada Lovelace <ada@example.com> Ada <ada@users.noreply.example.com>
<new@example.com> <old@example.com>
```

## Go

```go
// Package demo counts notes.
package demo

import (
	"fmt"
	"regexp"
)

var (
	word = regexp.MustCompile(`(?i)\b(?P<word>[a-z]+(?:['-][a-z]+)*)\b`)
	pair = regexp.MustCompile(`^(?P<key>[[:alpha:]_]\w*)\s*=\s*(\d{1,3}|"[^"]*")$`)
)

type Note struct {
	Title string `json:"title"`
	Words int    `json:"words,omitempty"`
}

func (n *Note) Ratio() float64 { return float64(n.Words) / 2.5e3 }

func Count[T comparable](xs []T, x T) (n int) {
	for _, v := range xs {
		if v == x {
			n++
		}
	}
	return
}

func main() {
	ch := make(chan int, 0x10)
	go func() { defer close(ch); ch <- len(word.FindAllString("a b", -1)) }()
	fmt.Printf("%d words, %q\n", <-ch, 'é')
}
```

## GraphQL

```graphql
"""
A character in the films.
"""
interface Character implements Node {
  id: ID!
  name: String!
  friends(first: Int = 10): [Character] @deprecated(reason: "Use `friendsConnection`.")
}

enum Episode { NEWHOPE EMPIRE JEDI }

directive @auth(requires: Role = ADMIN) repeatable on OBJECT | FIELD_DEFINITION

query HeroAndFriends($episode: Episode = JEDI, $withFriends: Boolean!) {
  hero(episode: $episode) {
    name
    avatar: profilePic(size: 64)
    friends @include(if: $withFriends) {
      ...CharacterParts
      ... on Droid { primaryFunction }
    }
  }
}

fragment CharacterParts on Character { id, name }
```

## Groovy

```groovy
#!/usr/bin/env groovy
import groovy.sql.Sql
import java.util.regex.Pattern

/**
 * Greets users, stored and searched; see {@link Sql}.
 * @param name who to greet
 */
@CompileStatic
class Greeter implements Named {
    private static final int MAX = 1_000
    String name

    Greeter(String name) { this.name = name }

    String greet(int times = 1) {
        "Hello, ${name.capitalize()}! " * times + "($name.size letters)"
    }

    List<String> findUsers(Sql sql, int age) {
        sql.rows("SELECT name FROM users WHERE age > ${age} ORDER BY name")*.name
    }
}

def emails = ~/(\w+)@(\w+)\.com/
def ok = 'ada@example.com' ==~ emails ? 'valid' : 'invalid'
def pipeline = [stage: 'build', steps: 3]
node('linux') {
    stage('Build') { sh "./gradlew build -Pversion=${env.BUILD_ID}" }
}
```

## Dart

```dart
import 'package:sqflite/sqflite.dart';

/// Greets users, stored and searched; see [Database.rawQuery] and `greet()`.
sealed class Greeter {
  const Greeter(this.name, {required this.times});
  final String name;
  final int times;

  String get greeting => 'Hello, ${name.toUpperCase()}! ' * times + '($name)';

  Future<List<String>> findUsers(Database db, int age) async {
    final rows = await db.rawQuery(
      'SELECT name FROM users '
      'WHERE age > ? ORDER BY name', [age]);
    return [for (final r in rows) r['name'] as String];
  }
}

final emails = RegExp(r'(\w+)@(\w+)\.com');
final ok = emails.hasMatch('ada@example.com') ? 'valid' : 'invalid';
final label = switch (1_000) { int n when n > 999 => 'big', _ => 'small' };
```

## Elixir

```elixir
defmodule Greeter do
  @moduledoc """
  Greets users, stored and searched; see `Greeter.greet/2`.
  """
  import Ecto.Query, only: [from: 2]
  alias MyApp.{Repo, User}

  @max 1_000

  @doc "Greets `name`, `times` over."
  def greet(name, times \\ 1) when is_binary(name) and times > 0 do
    "Hello, #{String.capitalize(name)}! " |> String.duplicate(times)
  end

  def find_users(age) do
    from(u in User, where: u.age > ^age and fragment("lower(?) LIKE 'a%'", u.name))
    |> Repo.all()
    |> Enum.map(&{&1.id, &1.name})
  end

  def valid?(email), do: email =~ ~r/^(\w+)@(\w+)\.com$/i

  def render(assigns) do
    ~H"""
    <ul class={@class}>
      <li :for={user <- @users}>{user.name}</li>
    </ul>
    """
  end
end
```

## Fish

```fish
function mkcd --description 'Make a directory and enter it' -a dir
    if test -z "$dir"; or not set -q argv[1]
        echo "usage: mkcd DIR" >&2
        return 1
    end
    command mkdir -p -- $dir && cd $dir
end

for f in ~/.config/fish/conf.d/*.fish
    set -l name (string replace -r '^.*/([^/]+)\.fish$' '$1' $f)
    switch $name
        case 'abbr*' '_*'
            continue
    end
    source $f 2>/dev/null; or echo "can't read $f[1] ($(date +%T))" >&2
end

set -gx PATH {$HOME/.local,/opt}/bin $PATH
```

## Haskell

```haskell
{-# LANGUAGE OverloadedStrings, QuasiQuotes #-}
-- | Greetings, stored and searched.
module Greet (Greeting (..), greet, findUsers) where

import qualified Data.Map.Strict as M
import Database.PostgreSQL.Simple (Connection, Only (..), query)
import Text.Regex.TDFA ((=~))

data Greeting = Greeting { who :: !Text, times :: Int }
  deriving (Show, Eq)

class Monad m => MonadGreet m where
  greet :: Greeting -> m ()

-- | Users whose name looks like a greeting's.
findUsers :: Connection -> Text -> IO [(Int, Text)]
findUsers conn name
  | name =~ ("^[A-Z][a-z]+$" :: String) =
      query conn "SELECT id, name FROM users WHERE name = ?" (Only name)
  | otherwise = pure []

counts :: [Greeting] -> M.Map Text Int
counts = foldr (\g -> M.insertWith (+) (who g) (times g)) M.empty

banner :: Text
banner = "hello, \
         \world" <> [r|raw {- text -}|] <> show (0x1F, 1_000, 'λ')
```

## HTML

```html
<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>ada &mdash; a markdown viewer</title>
  <!-- inline CSS and JavaScript on their own lexers -->
  <style>
    body { background: #282828; margin: 2.5rem; }
  </style>
</head>
<body class="dark" data-version='1.0'>
  <h1 id="top">ada</h1>
  <p>Views <a href="https://example.com/?a=1&amp;b=2">markdown</a> &amp; code.</p>
  <img src="ada.jpg" alt="ada the cat" width=320>
  <script type="module">
    const n = document.querySelectorAll("p").length;
    console.log(`paragraphs: ${n}`);
  </script>
</body>
</html>
```

## HTTP Request and Response

```http
### Log in, and keep the token
# @name login
@host = https://api.example.com

POST {{host}}/v1/sessions?client=ada%2F1.4&verbose={{debug}} HTTP/1.1
Content-Type: application/json; charset=utf-8
Authorization: Basic {{user}} {{password}}

{
  "device": "{{$random.uuid}}",
  "scopes": ["read", "write"],
  "ttl": {{ttl}}
}

> {%
  client.test("logged in", () => {
    client.assert(response.status === 201, `got ${response.status}`);
  });
  client.global.set("token", response.body.token.replace(/^Bearer\s+/i, ""));
%}

HTTP/1.1 201 Created
Date: Thu, 17 Dec 2026 09:30:00 GMT
Cache-Control: no-store, max-age=0
Content-Type: application/json

{"token": "Bearer 8f14e45f", "expires": 3600}

### A missing page
GET {{host}}/v1/{tenant}/pages/:id
    ?fields=title,body
    &limit=10
Accept: text/html

HTTP/2 404 Not Found
Content-Type: text/html

<!doctype html>
<title>Not found</title>

### Upload a file, and a form
POST {{host}}/v1/files
Content-Type: multipart/form-data; boundary=part

--part
Content-Disposition: form-data; name="file"; filename="notes.txt"

< ./notes.txt
--part--

###
POST {{host}}/v1/search
Content-Type: application/x-www-form-urlencoded

q=station&sort=-date
```

## INI

```ini
; ada's desktop entry and a few settings
[Desktop Entry]
Name=ada
Exec=ada %f
Terminal=true
MimeType=text/markdown;text/x-markdown;

[settings]
width = 100
ratio = 2.5
theme = "gruvbox-dark"   # inline comment
path = C:\Users\ada\notes
enabled = yes
```

## Java

```java
package ada.demo;

import java.util.*;
import java.util.regex.Pattern;

/** Counts the notes. */
@SuppressWarnings("unchecked")
public final class Counter<T extends Comparable<T>> implements AutoCloseable {
    private static final Pattern WORD = Pattern.compile("(?<word>\\p{L}+(?:'\\p{L}+)?)|\\d{1,3}(?:,\\d{3})*+");
    private static final Pattern DATE = Pattern.compile("(?<year>\\d{4})-(?<month>\\d{2})(?:-\\d{2})?+(?![\\p{L}&&[^x]])");
    private final Map<String, Integer> counts = new HashMap<>();
    private double ratio = 2.5e3, small = .5f;
    private long mask = 0xFF_FFL;

    @Override
    public void close() throws Exception {
        for (var e : counts.entrySet()) {
            if (e.getValue() > 10 && !e.getKey().isEmpty()) {
                System.out.printf("%s: %d%n", e.getKey(), e.getValue());
            }
        }
        String block = """
            text block "quoted" \t
            """;
        char c = '\n';
        Runnable r = () -> counts.clear(); /* lambda */
    }
}
```

## Java Properties

```properties
# messages for the viewer
! another comment style
app.name = ada
app.version=1.0.0
app.ratio: 2.5
greeting = Hello, {0}! You have {1,number} new notes.
path.windows = C:\\Users\\ada
unicode = caf\u00e9
long.value = first line \
    continued line
key\ with\ spaces = value
empty.value =
```

## JavaScript

```js
// count the words in notes
import { readFile } from "node:fs/promises";

const WORD = /(?<word>[\p{L}\d]+(?:-[\p{L}\d]+)*)/gu;
const HEADING = new RegExp("^(#{1,6})\\s+(.+?)\\s*#*$", "m");
const DATE = /^(?<y>\d{4})-(?<m>0[1-9]|1[0-2])(?=T|$)/u, TODO = new RegExp("\\b(?:TODO|FIXME)\\b", "i");
const ratio = 2.5e3, mask = 0xff, big = 10n;

/** A note with a title. */
export class Note extends Base {
  #words = 0;
  static from(title) { return new Note(title); }
  get ratio() { return this.#words / ratio; }
}

export async function count(paths, { limit = 16 } = {}) {
  const notes = await Promise.all(paths.map(async (p) => {
    const text = await readFile(p, "utf8");
    return { title: p, words: text.match(WORD)?.length ?? 0 };
  }));
  for (const [i, n] of notes.entries()) {
    if (n.words > limit) console.log(`${i}: ${n.title}\t${n.words / ratio}`);
  }
  return notes.filter(({ words }) => words > 0); /* block */
}

const Badge = styled.span`
  color: ${(p) => p.color}; &:hover { opacity: 0.8; }
`;
```

## JQ

```jq
#!/usr/bin/env -S jq -rf
# open pull requests by author, the slowest first
import "dates" as dates;

def age: (now - (.created_at | fromdateiso8601)) / 86400 | floor;
def plural($n; one): if $n == 1 then one else one + "s" end;

map(select(.state == "open" and (.draft | not)))
| group_by(.user.login)
| map({
    author: .[0].user.login,
    count: length,
    "oldest": (map(age) | max),
    bugs: [.[] | select(.title | test("^(fix|bug)(\\(\\w+\\))?:"; "i")) | .number],
  })
| sort_by(-.oldest)[:$ARGS.named.top // 10]
| .[] as {$author, $count, oldest: $days} ?// $days
| "\($author): \($count) \(plural($count; "PR")), \(
    if $days > 30 then "**\($days)**" else $days end
  ) \(plural($days; "day"))"
```

## JSON

```json
{
  "name": "ada",
  "version": "1.0.0-rc.1",
  "tags": ["markdown", "viewer", "tui"],
  "ratio": 2.5,
  "big": 1e3,
  "negative": -0.25e-4,
  "escaped": "tab\there \"quoted\" \u00e9 \\ back",
  "enabled": true,
  "parent": null,
  "nested": { "depth": 3, "items": [{}, [], [1, 2, 3]] }
}
```

## Known Hosts

```known_hosts
# OpenSSH's known hosts
github.com,140.82.121.4 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl
[localhost]:2222,[::1]:2222 ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTY= dev box
|1|JfKTdBh7rNbXkVAQCRp4OQoPfmI=|USECr3SWf1JUPsms5AqfD5QfxkM= ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC1
@cert-authority *.example.com ssh-dss AAAAB3NzaC1kc3MAAACBAP== ca
```

## Kotlin

```kotlin
package ada.demo

import kotlin.math.PI

val WORD = Regex("""(?<word>\p{L}+)(?:-\p{L}+)*""")
val DATED = "^\\d{4}-\\d{2}-\\d{2}_[\\w-]+\\.md$".toRegex()

/** A note with a title. */
@JvmInline
value class Title(val text: String)

data class Note(val title: Title, val words: Int = 0) {
    val ratio: Double get() = words / 2.5
}

sealed interface Shape { fun area(): Double }

fun <T : Comparable<T>> max(a: T, b: T): T = if (a > b) a else b

suspend fun main(args: Array<String>) {
    val notes = listOf(Note(Title("ada"), 1_000), Note(Title("bat")))
    val big = 1e3 + 0xFFL + PI
    val date = Regex("""(?<y>\d{4})-(?<m>\d{2})(?:-\d{2})?""")
    val blanks = "\\s+(?=\\p{Lu})".toRegex()
    for ((i, n) in notes.withIndex()) {
        when {
            n.words > 500 -> println("$i: ${n.title.text} is long\t(${n.ratio})")
            else -> println("""raw "$i" string""")
        }
    }
    notes.filter { it.words > 0 && WORD.matches(it.title.text) }.forEach(::println) // line comment
}
```

## Lisp (Common Lisp)

```lisp
;;;; count the words in notes
(defpackage :ada.demo (:use :cl) (:export #:count-words))
(in-package :ada.demo)

(defparameter *ratio* 2.5)
(defconstant +mask+ #xFF)

(defstruct note title (words 0 :type fixnum))

(defun count-words (text &optional (sep #\Space) &key (limit 16))
  "Counts the words in TEXT."
  (declare (type string text) (optimize (speed 3)))
  (let ((n 1))
    (loop for c across text
          when (char= c sep) do (incf n)
          finally (return (min n limit)))))

(defmacro with-note ((var title) &body body)
  `(let ((,var (make-note :title ,title)))
     ,@body))

#| block comment |#
(format t "~a: ~,2f~%" "ada" (/ (count-words "a b c") *ratio* 1e3))
```

## log

```log
2026-11-02 22:49:42.118 INFO  [main] ada::app: opened README.md (12 blocks, 3 code)
2026-11-02T22:49:42.207+01:00 DEBUG highlight: lexed 1,204 lines in 0.8 ms
2026-11-02 22:49:43,001 WARN  images: kitty probe timed out after 250ms, falling back to halfblocks
2026-11-02 22:49:44 ERROR print: failed to read /tmp/missing.md: No such file or directory (os error 2)
[2026-11-02 22:49:45] TRACE layout::table width=80 cols=4 rows=17
Nov  2 22:49:46 host kernel: [12345.678901] usb 1-2: new high-speed USB device number 5
E1102 22:49:47.000123   4021 server.go:88] connection reset by peer, retrying in 2s
```

## Lua

```lua
-- count the words in a note
local M = {}

--[[ a block
comment ]]
local ratio, big, mask = 2.5, 1e3, 0xFF

function M.count(text)
  local n = 0
  for _ in string.gmatch(text, "%w+") do
    n = n + 1
  end
  return n
end

local function greet(name, ...)
  local msg = ("Hello, %s!\t"):format(name or "ada")
  print(msg, select("#", ...), [[long "string"]])
  if n ~= nil and not done then goto continue end
  ::continue::
end

setmetatable(M, { __index = function(t, k) return rawget(t, k) end })
return M
```

## Manpage

```man
LS(1)                            User Commands                            LS(1)

NAME
     ls - list directory contents

SYNOPSIS
     ls [OPTION]... [FILE]...

DESCRIPTION
     List information about the FILEs (the current directory by default).  Sort
     entries alphabetically if none of -cftuvSUX nor --sort is specified.

     -a, --all
            do not ignore entries starting with .

     --color[=WHEN]
            color the output WHEN; more info below

   Exit status:
     0      if OK,

ENVIRONMENT
     LS_COLORS
            the colors, read by dircolors(1) from $HOME/.dir_colors

GNU coreutils 9.12                October 2026                            LS(1)
```

## Makefile

```makefile
# build ada and its fuzz targets
CARGO ?= cargo
PROFILE := release
FEATURES = onig
SRC := $(wildcard src/*.rs) $(shell find ada-parse -name '*.rs')

.PHONY: all test clean

all: target/$(PROFILE)/ada

target/$(PROFILE)/ada: $(SRC) Cargo.toml
	$(CARGO) build --$(PROFILE) --features "$(FEATURES)"
	@echo "built $@ from $(words $^) files"

test: all
	$(CARGO) test --all-targets -- --nocapture

ifeq ($(OS),Windows_NT)
EXE := .exe
else
EXE :=
endif

clean:
	-rm -rf target/$(PROFILE) $(patsubst %.o,%.d,$(OBJS))
```

## Markdown

````markdown
---
title: Notes
---
# Heading *one*

- a list with **bold**, _italic_, ~~struck~~ and `code`
1. [a link](https://example.com "title"), ![an image](cat.png), <https://auto.link>
> a quote, &amp; an entity, \* an escape <!-- a comment -->

| a | b |
|---|:-:|
| 1 | 2 |

```rust
let s = "a fence's code, in its language";
```

[ref]: https://example.com
````

## MIPS Assembly

```mips
# GAS's syntax, linux's regdef.h names
	.set	noreorder
	.globl	strlen
	.ent	strlen
strlen:	move	v0, a0
1:	lbu	t0, 0(v0)
	bnez	t0, 1b
	 addiu	v0, v0, 1	# the delay slot
	jr	ra
	 subu	v0, v0, a0
	.end	strlen

# MARS's: `$` registers, syscalls, macros
.data
msg:	.asciiz	"hello\n"
.text
.macro	print (%label)
	li	$v0, 4
	la	$a0, %label
	syscall
.end_macro
main:	print	msg
	lui	$t0, %hi(table)
	lw	$t1, %lo(table)($t0)
	jr	$31
```

## nginx

```nginx
# /etc/nginx/conf.d/app.conf
upstream app { server 127.0.0.1:8080 weight=5; }
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
server {
    listen 443 ssl http2;
    server_name example.com;
    client_max_body_size 10m;
    location ~* \.(css|js|png)$ { expires 30d; }
    location /api/ {
        proxy_set_header Upgrade $http_upgrade;
        proxy_pass http://app;
    }
    location /hello {
        content_by_lua_block {
            local name = ngx.var.arg_name or "world"
            ngx.say("hello, ", name, "!")
        }
    }
    if ($http_user_agent ~ MSIE) { rewrite ^(.*)$ /msie/$1 break; }
}
```

## Nix

```nix
{ lib, stdenv, fetchFromGitHub, ... }:

let
  inherit (lib) optional;
  version = "1.4.2";
  major = builtins.head (builtins.match "([0-9]+)\\..*" version);
in
stdenv.mkDerivation rec {
  pname = "hello";
  inherit version;

  src = fetchFromGitHub {
    owner = "example";
    repo = pname;
    rev = "v${version}";
    hash = "sha256-AAAA";
  };

  # TODO: drop once upstream fixes the build
  patches = [ ./fix-build.patch ] ++ optional stdenv.isDarwin ./darwin.patch;
  configureFlags = [ "--prefix=${placeholder "out"}" "--with-scale=1.5" ];
  passthru.tests = import ./tests.nix { inherit lib; };

  postInstall = ''
    install -Dm644 ${./hello.desktop} $out/share/applications/hello.desktop
    echo "built ''${pname} $${HOME}"
  '';

  meta = with lib; {
    description = builtins.readFile ./description.txt;
    homepage = https://example.org/hello;
    license = licenses.gpl3Plus;
    platforms = platforms.unix;
  };
}
```

## Objective-C

```objc
#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

@interface Store : NSObject <NSCopying>
@property (nonatomic, copy, readonly) NSArray<NSString *> *names;
- (nullable instancetype)initWithPath:(NSString *)path error:(NSError **)error;
@end

@implementation Store {
  FMDatabase *_db;
}

- (nullable instancetype)initWithPath:(NSString *)path error:(NSError **)error {
  if ((self = [super init])) {
    _db = [FMDatabase databaseWithPath:path];
    [_db executeUpdate:@"CREATE TABLE IF NOT EXISTS t (name TEXT NOT NULL)"];
  }
  return self;
}

- (void)load:(void (^)(NSArray<NSString *> *names))done {
  NSRegularExpression *re = [NSRegularExpression regularExpressionWithPattern:@"^[a-z]+\\d*$"
                                                                      options:0
                                                                        error:nil];
  dispatch_async(dispatch_get_main_queue(), ^{
    FMResultSet *rs = [self->_db executeQuery:@"SELECT name FROM t WHERE name LIKE ?", @"a%"];
    NSLog(@"%@ matched %lu", re.pattern, (unsigned long)[rs columnCount]);
    done(@[@"one", @"two"]);
  });
}

@end

NS_ASSUME_NONNULL_END
```

## Objective-C++

```objc++
#import "Bridge.h"
#include <memory>

@implementation Bridge {
  std::unique_ptr<app::Engine> _engine;
}

- (void)start:(NSDictionary<NSString *, id> *)options {
  auto count = [options[@"count"] integerValue];
  _engine = std::make_unique<app::Engine>(static_cast<int>(count));
  [self.delegate bridge:self didStart:_engine->ready()];
}

@end
```

## Perl

```perl
use strict;
use v5.36;

package Greeter 1.0;

=head1 NAME

Greeter - greets users, stored and searched; see L<DBI> and C<greet()>.

=cut

sub new ($class, %args) { return bless { name => 'World', %args }, $class }

sub greeting ($self, $times = 1) {
    my $name = $self->{name} =~ s/^\s+|\s+$//gr;
    return "Hello, \U$name\E! " x $times . sprintf('(%d)', length $name);
}

sub find_users ($dbh, $age) {
    my $rows = $dbh->selectall_arrayref(
        'SELECT name FROM users WHERE age > ? ORDER BY name', {}, $age);
    return map { $_->[0] } @$rows;
}

my @emails = grep { /^(\w+)@(\w+)\.com$/ } qw(ada@example.com bob@invalid);
print <<~EOT;
    Valid: @emails
    EOT
```

## PHP

```php
<?php
declare(strict_types=1);

namespace App\Http\Controllers;

use App\Models\User;

/**
 * Lists the users.
 * @param  int  $page
 */
#[Route('/users', methods: ['GET'])]
final class UserController extends Controller
{
    public function __construct(private readonly UserRepository $users) {}

    public function index(int $page = 1): array
    {
        $rows = $this->users->query('SELECT id, name FROM users WHERE active = 1');
        $name = preg_replace('/[\s\x00-\x1F]{2,}/u', ' ', trim($rows[0]['name'] ?? ''));
        preg_match('/^(?<user>[\w.+-]+)@(?<host>[\w-]+(?:\.[\w-]+)+)$/', $rows[0]['email'], $m);
        return ['page' => $page, 'greeting' => "Hello {$name}!", 'count' => \count($rows)];
    }
}
?>
<ul>
<?php foreach ($users as $user): ?>
  <li class="user"><?= htmlspecialchars($user->name) ?></li>
<?php endforeach; ?>
</ul>
```

## PowerShell

```ps1
<#
  .SYNOPSIS
  Counts the words in notes.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Path,
    [int] $Limit = 0x10
)

$ratio = 2.5e3
$notes = Get-ChildItem -Path $Path -Filter *.md -Recurse

foreach ($note in $notes) {
    $words = (Get-Content $note.FullName -Raw) -split '\s+' | Measure-Object
    if ($note.Name -match '^(?<date>\d{4}-\d{2}-\d{2})_(?<slug>[\w-]+)\.md$') { $slug = $Matches.slug }
    if ($words.Count -gt $Limit -and -not $note.Name.StartsWith('_')) {
        Write-Host "$($note.Name): $($words.Count / $ratio)`t" -ForegroundColor Green
    }
}

$here = @"
here-string $env:USERNAME
"@
try { throw [System.IO.IOException]::new("oops") } catch { Write-Error $_ } # comment
```

## Protocol Buffer

```proto
// The station's readings, as it sends them.
edition = "2023";

package weather.v1;

import "google/api/annotations.proto";
import "google/protobuf/timestamp.proto";

option java_package = "com.example.weather.v1";
option features.field_presence = IMPLICIT;

message Reading {
  reserved 4, 9 to 11;
  reserved "humidity";

  enum Unit {
    UNIT_UNSPECIFIED = 0;
    CELSIUS = 1;
    KELVIN = 2 [deprecated = true];
  }

  string station = 1 [(buf.validate.field).string.pattern = "^[A-Z]{3}-\\d+$"];
  .google.protobuf.Timestamp taken_at = 2;
  map<string, double> values = 3;
  oneof source {
    Sensor sensor = 5;
    string operator = 6;
  }
}

/* What measures. */
message Sensor {
  int32 id = 1;
}

service Weather {
  rpc Watch(WatchRequest) returns (stream Reading) {
    option (google.api.http) = {
      get: "/v1/{station=stations/*}/readings"
      additional_bindings { post: "/v1/readings:watch" body: "*" }
    };
  }
}
```

## Protocol Buffer (TEXT)

```textproto
# proto-file: weather.proto
# proto-message: Reading
station: "LHR-27"
taken_at { seconds: 1766000000 nanos: 500 }
values { key: "air" value: 21.5 }
values { key: "ground" value: -3e-1 }
sensor: < id: 0x1F >
[weather.v1.calibrated]: true
tags: ["roof", 'north\tside']
```

## Python

```python
#!/usr/bin/env python3
"""Count the words in notes."""
from __future__ import annotations

import re
from dataclasses import dataclass

WORD = re.compile(r"(?P<word>[^\W\d_]+(?:'[^\W\d_]+)?)|\d{1,3}(?:,\d{3})*")
DATE = re.compile(r"(?P<year>\d{4})-(?P<month>0[1-9]|1[0-2])(?:-(?P<day>\d{2}))?(?=\.md$)")


@dataclass(frozen=True)
class Note:
    title: str
    words: int = 0

    @property
    def ratio(self) -> float:
        return self.words / 2.5e3


async def main(paths: list[str], *, limit: int = 0x10) -> None:
    notes = [Note(p, len(WORD.findall(open(p).read()))) for p in paths]
    for i, n in enumerate(notes):
        if n.words > limit and not n.title.startswith("_"):
            print(f"{i}: {n.title!r:>10} {n.ratio:.2f}\t", b"bytes\n")
    lambda x: x ** 2  # comment
```

## R

```r
library(dplyr)

# Greetings ----

#' Greet users by name
#'
#' @param users,times The names, and how often.
#' @export
greeting <- function(users, times = 1L, ...) {
  name <- gsub("^\\s+|\\s+$", "", users %||% "World")
  strrep(sprintf("Hello, %s! ", name), times)
}

find_users <- function(con, age) {
  # SQL in a raw string, then stringr's regexes (ICU's) and base's with `perl = TRUE`
  DBI::dbGetQuery(con, r"(
    SELECT name, email FROM users
    WHERE age > ? -- adults
    ORDER BY name)", params = list(age)) |>
    filter(stringr::str_detect(email, "^\\w+@\\w+\\.com$")) |>
    mutate(host = sub("(?<user>.*?)@(?=\\w)", "", email, perl = TRUE)) |>
    mutate(first = purrr::map_chr(name, \(x) toupper(x)), n = row_number())
}

fit <- lm(mpg ~ wt + factor(cyl), data = mtcars, subset = hp < 1.5e2)

# C++ ----
Rcpp::cppFunction("
  // the sum of the squares
  double sum_sq(NumericVector x) {
    double total = 0;
    for (auto v : x) total += v * v;
    return total;
  }")

# HTML, CSS, SCSS and JavaScript ----
ui <- fluidPage(
  tags$head(
    tags$style(HTML("
      .greeting > b { color: #3498db; margin: 0 auto; }
      @media (max-width: 600px) { .greeting { display: none; } }
    ")),
    tags$script("console.log('ready');")
  ),
  HTML("<p class=\"greeting\">Hello, <b>World</b>!</p>"),
  theme = sass::sass("$accent: #3498db; a { &:hover { color: darken($accent, 10%); } }")
)

plot_users(fit) |> htmlwidgets::onRender(r"(
  function(el, x) {
    el.on('plotly_click', (d) => {
      const name = d.points[0].text ?? "nobody"; // the first
      alert(`Hello, ${name}!`);
    });
  })")
```

## Racket

```rkt
#lang racket/base
;; count the words in notes
(require racket/string racket/list)
(provide count-words (struct-out note))

(struct note (title words) #:transparent)

(define ratio 2.5)
(define word-rx #px"\\w+")
(define pair-rx #px"^([[:alpha:]_]+)\\s*=\\s*(\\d{1,3}|\"[^\"]*\")$")

(define (count-words text #:limit [limit 16])
  (min limit (length (regexp-match* word-rx text))))

(define/contract (ratio-of n)
  (-> note? real?)
  (/ (note-words n) ratio 1e3))

(for ([n (in-list (list (note "ada" 1000) (note "bat" 0)))]
      #:when (> (note-words n) 0))
  (printf "~a: ~a\n" (note-title n) (ratio-of n)))

(match (list 1 2) [(list a b) (+ a b)] [_ #f])
#;(displayln "commented out")
```

## RISC-V Assembly

```riscv
#include <asm/asm.h>
	.option	norelax
	.section .text.init, "ax", @progbits
	.globl	_start
_start:	addi	sp, sp, -16	# a frame
	sd	ra, 8(sp); sd s0, 0(sp)
1:	auipc	a0, %pcrel_hi(msg)
	addi	a0, a0, %pcrel_lo(1b)
	csrrw	t0, mscratch, t0
	vsetvli	t1, a2, e32, m2, ta, ma
	vle32.v	v8, (a1), v0.t
	fcvt.w.d	a0, fa1, rtz
	beqz	x5, 1b
	ecall
```

## Ruby

```ruby
# frozen_string_literal: true
require "json"

module Shop
  class Invoice < ApplicationRecord
    TAX_RATE = 0.25
    SKU = /\A(?<prefix>[A-Z]{2,4})-(?<number>\d+)\z/
    LINE = %r{
      ^(?<sku>[A-Z]+-\d+)\s+          # the article
      (?<qty>\d+)\s*[x×]\s+           # how many
      \$?(?<price>\d+(?:\.\d\d)?)$    # its price
    }x
    attr_reader :lines

    def self.parse(text) = new(JSON.parse(text, symbolize_names: true))

    def initialize(lines = [], total: 0, **opts, &on_change)
      @lines, @total = lines, total
    end

    def to_s
      "Invoice ##{id}: #{format('%.2f', total * (1 + TAX_RATE))}\n"
    end

    def overdue?(today = Date.today) = due_on < today && !paid?

    def self.line(text) = LINE.match(text)&.named_captures&.transform_keys(&:to_sym)

    def summary
      lines.group_by { |l| l.sku[/^[A-Z]+/] }.map do |prefix, items|
        "#{prefix}: #{items.sum(&:amount)}"
      end
    end

    def totals_sql
      <<~SQL
        SELECT sku, SUM(amount) FROM lines
        WHERE invoice_id = #{id} -- this invoice
        GROUP BY sku
      SQL
    end
  end
end

words = %w[draft sent paid] + %i(void)
puts words.grep(/^p/i).first&.upcase || ?-
```

## Rust

```rust
//! Spans over a line.
use regex::Regex;
use std::{borrow::Cow, ffi::CStr, fmt};

/// A highlighted stretch of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span<'a> {
    text: &'a str,
    kind: u16,
}

impl<'a> Span<'a> {
    pub const MAX: usize = 0xffff;

    pub fn label(&self) -> Cow<'a, str> {
        match self.kind {
            0 => Cow::Borrowed(self.text),
            k @ 1..=9 => format!("{k}: {:>8}", self.text).into(),
            _ => r#"raw "string""#.into(),
        }
    }
}

fn ratio<T: Into<f64>>(x: T) -> f64 {
    let pair = Regex::new(r#"^(?<key>[\p{L}_][\w--\d]*)\s*=\s*(\d{1,3}|"[^"]*")$"#).unwrap();
    let scale = 2.5_f64 * 1e3; /* block comment */
    x.into() / scale + b'\n' as f64 + '\u{e9}' as u32 as f64
}

fn dated(name: &str) -> Option<(u16, u8)> {
    let re = Regex::new(r"^(?P<y>\d{4})-(?P<m>0[1-9]|1[0-2])-\d{2}_[\w-]+\.md$").ok()?;
    let c = re.captures(name)?;
    Some((c["y"].parse().ok()?, c["m"].parse().ok()?))
}

bitflags::bitflags! {
    /// What a span is.
    pub struct Flags: u8 {
        const BOLD = 1 << 0;
        const LINK = Self::BOLD.bits() << 1;
    }
}

fn r#type(r#match: &str) -> &'static CStr {
    if r#match.is_empty() { c"none\n" } else { cr#"a "raw" C string"# }
}

macro_rules! span { ($t:expr) => { Span { text: $t, kind: 0 } }; }
```

## Scala

```scala
package com.example

import scala.util.{Try, Success => S}

/** A parser of greetings.
  * @param name who to greet
  */
final case class Greeter[F[_]: Monad](name: String, times: Int = 1):
  private val Pattern = """hello,\s+(\w+)""".r

  def greet(xs: List[String]): F[Unit] =
    for {
      x <- xs
      if x.nonEmpty
    } yield println(s"Hello, $name and ${x.toUpperCase}!")

  def parse(line: String): Option[String] = line match
    case Pattern(who) => Some(who)
    case _            => None

  val users = sql"SELECT id, name FROM users WHERE active = $true"
  val page = <p class="hi">{name} &amp; friends</p>

given Ordering[Greeter[?]] = Ordering.by(_.times)
```

## Scheme

```scheme
;; count the words in a string
(define-library (ada demo)
  (export count-words)
  (import (scheme base) (scheme char)))

(define ratio 2.5)

(define (count-words text)
  (let loop ((chars (string->list text)) (n 1))
    (cond ((null? chars) n)
          ((char-whitespace? (car chars)) (loop (cdr chars) (+ n 1)))
          (else (loop (cdr chars) n)))))

(define-record-type note
  (make-note title words)
  note?
  (title note-title)
  (words note-words))

#;(display "commented out datum")
(define-syntax swap!
  (syntax-rules () ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))

(when (and #t (not #f)) (display (/ (count-words "a b c") ratio 1e3)) (newline))
#| block comment |#
```

## SCSS

```scss
// ada's site, in Sass
@use "sass:math";
$base: 16px;
$palette: (bg: #282828, fg: #ebdbb2);

@mixin card($pad: 2.5rem) {
  padding: $pad;
  border-radius: math.div($base, 4);
}

.note {
  @include card;
  color: map-get($palette, fg);
  &:hover { color: darken(#ebdbb2, 10%); }
  &--draft { opacity: 0.5; }
  #{&}__title { font-size: $base * 1.5; }

  @each $name, $color in $palette {
    .theme-#{$name} { background: $color; }
  }
  @if $base > 12px { margin: 0 } @else { margin: 1px }
}
```

## SQL

```sql
-- notes and their words
CREATE TABLE IF NOT EXISTS notes (
    id      INTEGER PRIMARY KEY,
    title   VARCHAR(200) NOT NULL,
    words   INT DEFAULT 0,
    ratio   DECIMAL(5, 2) DEFAULT 2.5,
    created TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

/* the long ones */
SELECT n.title,
       COUNT(*) AS edits,
       AVG(n.words) / 1e3 AS kwords
FROM notes AS n
LEFT JOIN edits e ON e.note_id = n.id
WHERE n.title LIKE 'ada%' AND n.words > 0x10
GROUP BY n.title
HAVING COUNT(*) >= 2
ORDER BY kwords DESC
LIMIT 10;
```

## SSH Config

```ssh_config
# ~/.ssh/config
Host bastion *.corp !legacy.corp
  HostName 10.0.0.5
  User deploy
  Port 2222
  IdentityFile ~/.ssh/id_ed25519
  ForwardAgent yes
  ServerAliveInterval 60s
  Ciphers chacha20-poly1305@openssh.com,aes256-ctr,3des-cbc
  ProxyCommand ssh -W %h:%p jump.example.com
Match host *.lab exec "test -S ~/.ssh/agent.sock"
  IdentityAgent none
```

## SSHD Config

```sshd_config
# /etc/ssh/sshd_config
Port 22
ListenAddress 0.0.0.0
PermitRootLogin no
KexAlgorithms curve25519-sha256,diffie-hellman-group1-sha1
RekeyLimit 1G 1h
Subsystem sftp internal-sftp
Match Group sftp Address 10.0.0.0/8
  ChrootDirectory %h
  ForceCommand internal-sftp
```

## Svelte

```svelte
<script lang="ts" generics="T extends { id: string }">
  import { fade } from 'svelte/transition';

  let { readings, title = 'Station', row }: Props<T> = $props();
  let open = $state(false);
  const warmest = $derived(Math.max(...readings.map((r) => r.celsius)));
</script>

<svelte:head><title>{title}</title></svelte:head>

{#snippet degrees(value: number, unit = '°C')}
  <b class="degrees {value > 30 ? 'hot' : ''}">{value.toFixed(1)}&nbsp;{unit}</b>
{/snippet}

<button onclick={() => (open = !open)} aria-expanded={open}>{title}</button>
{#if open}
  <ul transition:fade|local={{ duration: 150 }} style:--max={warmest}>
    {#each readings as { id, celsius }, i (id)}
      <li class:first={i === 0} style="order: {i}">{@render degrees(celsius)}</li>
    {:else}
      <li>No readings yet</li>
    {/each}
  </ul>
{/if}

<style>
  .degrees { font-variant-numeric: tabular-nums; }
</style>
```

## Swift

```swift
import Foundation

/// A cache of decoded values, keyed by name.
@MainActor public final class Cache<Value: Decodable> {
    private(set) var entries: [String: Value] = [:]
    static let pattern = #/^(?<key>[a-z]+)-(\d+)$/#
    static let version = /v?(\d+)\.(\d+)(?:\.(\d+))?/

    func load(_ name: String, from url: URL) async throws -> Value? {
        if let hit = entries[name] { return hit }
        let (data, _) = try await URLSession.shared.data(from: url)
        let value = try JSONDecoder().decode(Value.self, from: data)
        entries[name] = value
        print("loaded \(name) (\(data.count) bytes) in \u{1F680}")
        return value
    }
}

protocol Store {
    func value(for key: String) -> Int?
}

let query = #"SELECT * FROM t WHERE name = "\#(name)""#
let report = """
    total: \(items.map { $0.price }.reduce(0, +))
    """
/* nested /* comments */ close here */ let ok = n > 0x1F ? true : false
```

## Terraform

```terraform
terraform {
  required_providers {
    aws = { source = "hashicorp/aws", version = "~> 5.0" }
  }
}

variable "subnets" {
  type = list(object({
    id     = string
    public = optional(bool, false)
  }))
  nullable = false
}

resource "aws_instance" "web" {
  count         = var.enabled ? length(var.subnets) : 0
  ami           = data.aws_ami.ubuntu.id
  subnet_id     = var.subnets[count.index].id
  tags          = merge(local.tags, { Name = "web-${count.index}" })
  user_data     = <<-EOT
    #!/bin/bash
    echo "hello ${var.name}, not $${HOME}"
    EOT

  dynamic "ebs_block_device" {
    for_each = { for d in var.disks : d.name => d if d.size > 0 }
    content {
      device_name = ebs_block_device.key
      volume_size = try(ebs_block_device.value.size, 8)
    }
  }
}

locals {
  public_ids = [for s in var.subnets : s.id if s.public] # a comment
  greeting   = "%{ if var.formal ~}Good day%{ else }Hi%{ endif ~}, ${var.name}!"
}

moved {
  from = aws_instance.old
  to   = aws_instance.web
}
```

## TOML

```toml
# ada's config
theme = "gruvbox-dark"
max_width = 100
ratio = 2.5
scale = 1e3
mask = 0xff_ff
born = 2026-11-02T22:49:42+01:00
escapes = "tab\there \u00e9"
literal = 'C:\no\escapes'
multi = """
first line
second line"""

[keys.viewer]
quit = ["q", "ctrl+c"]
inline = { search = "/", outline = "o" }

[[profiles]]
name = "print"
enabled = true
```

## TypeScript

```ts
// count the words in notes
import type { Stats } from "node:fs";

type Kind = "note" | "draft";

interface Note<T extends object = {}> {
  readonly title: string;
  words?: number;
  meta: T;
}

enum Level { Low = 1, High = 0x10 }

@sealed
export class Counter<T> implements Iterable<T> {
  private items: T[] = [];
  constructor(private readonly ratio: number = 2.5e3) {}
  *[Symbol.iterator](): Iterator<T> { yield* this.items; }
}

export function pick<T, K extends keyof T>(obj: T, ...keys: K[]): Pick<T, K> {
  const re = /^(?<key>[a-z_]\w*)(?:\[(\d+)\])?$/i;
  return keys.reduce((acc, k) => ({ ...acc, [k]: obj[k] }), {} as Pick<T, K>);
}

const n = { title: "ada" } satisfies Partial<Note>;
```

## TypeScriptReact

```tsx
import { useState, type FC } from "react";

interface Props {
  title: string;
  words?: number;
}

/** A note's card. */
export const Card: FC<Props> = ({ title, words = 0 }) => {
  const [open, setOpen] = useState<boolean>(false);
  const ratio = words / 2.5e3;
  const slug = title.toLowerCase().replace(/[^\p{L}\d]+/gu, "-");
  return (
    <div className="card" id={slug} data-words={words} onClick={() => setOpen(!open)}>
      <h2>{title}</h2>
      {open && <p style={{ opacity: 0.5 }}>ratio: {ratio.toFixed(2)}&nbsp;kw</p>}
      <Badge<number> value={0x10} />
      {/* a comment in JSX */}
    </div>
  );
};
```

## Vue Component

```vue
<script setup lang="ts">
import { computed, ref } from 'vue'

const { readings = [], title = 'Station' } = defineProps<{ readings?: Reading[]; title?: string }>()
const open = ref(false)
const warmest = computed(() => Math.max(...readings.map((r) => r.celsius)))
</script>

<template>
  <section :class="{ open }" :style="{ '--max': warmest }">
    <button type="button" @click.prevent="open = !open">{{ title.toUpperCase() }} &middot; {{ readings.length }}</button>
    <ul v-if="open">
      <li v-for="({ id, celsius }, i) in readings" :key="id" style="color: teal">
        <StationLink :to="`/readings/${id}`" #default="{ href }">{{ i + 1 }}. {{ href }}</StationLink>
        <b v-html="celsius > 30 ? '<i>hot</i>' : `${celsius} °C`" />
      </li>
    </ul>
    <p v-else>Closed</p>
  </section>
</template>

<style scoped lang="scss">
$gap: 4px;
section { &.open { gap: $gap * 2; } }
</style>
```

## x86_64 Assembly

```nasm
; NASM: hello, world on Linux x86-64
%define SYS_WRITE 1
%macro syscall3 4
    mov     rax, %1
    mov     rdi, %2
    lea     rsi, [rel %3]
    mov     rdx, %4
    syscall
%endmacro

section .data
msg     db      "hello, world", 10, `tab\t`
len     equ     $ - msg

section .text
global _start
_start:
    syscall3 SYS_WRITE, 1, msg, len
    vpaddd  zmm0{k1}{z}, zmm1, dword [rbx+rcx*4+0x40]
.done:
    xor     edi, edi
    mov     eax, 0x3c       ; exit
    syscall
```

## XML

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE feed SYSTEM "feed.dtd">
<!-- a feed of releases -->
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:ada="urn:ada:1">
  <title type="text">ada releases</title>
  <entry ada:id="42" draft='false'>
    <title>1.0.0-rc.1 &amp; friends</title>
    <updated>2026-11-02T22:49:42Z</updated>
    <content><![CDATA[<b>Lisp</b> highlighting & more]]></content>
    <link rel="alternate" href="https://example.com/ada?v=1&amp;x=2"/>
  </entry>
  <?render mode="print"?>
</feed>
```

## YAML

```yaml
%YAML 1.2
---
# CI for ada
name: ci
on:
  push:
    branches: [main, "release/*"]
env:
  RUSTFLAGS: -D warnings
  RATIO: 2.5
  MAX: 1e3
jobs:
  test: &defaults
    runs-on: ubuntu-latest
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v4
      - run: |
          cargo test --all-targets
          echo "done: ${{ github.sha }}"
  lint:
    <<: *defaults
    enabled: !!bool true
    note: >-
      folded text
      on two lines
...
```

## Z80 Assembly

```z80
; rgbds' (the Game Boy's SM83)
INCLUDE "hardware.inc"
SECTION "Main", ROM0[$150]
WaitVBlank::
	ldh	a, [rLY]
	cp	144
	jr	c, WaitVBlank
.copy
	ld	[hl+], a	; next byte
	dec	b
	jr	nz, .copy
	ret	z
	dw	`01233210

; sjasmplus' and TASM's: labels without `:`
	org	$8000
start	ld	hl, msg
	ex	af, af'
	ld	(ix+5), %10100101
loop	djnz	loop
	jp	po, start
msg	defb	"hi", 0

; 8080's, as CP/M's sources
	MVI	C,2
	MOV	A,M
	PUSH	PSW
```

## Zig

```zig
//! A ring buffer, and what prints it.
const std = @import("std");
const Allocator = std.mem.Allocator;

pub const Error = error{ Full, Empty } || Allocator.Error;

/// A fixed ring of `T`s, overwriting nothing.
pub fn Ring(comptime T: type, comptime capacity: usize) type {
    return struct {
        items: [capacity]T = undefined,
        head: usize = 0,
        len: usize = 0,

        const Self = @This();

        pub fn push(self: *Self, item: T) Error!void {
            if (self.len == capacity) return error.Full;
            self.items[(self.head +% self.len) % capacity] = item;
            self.len += 1;
        }
    };
}

const Shape = union(enum) {
    circle: f32,
    rect: struct { w: f32, h: f32 },

    fn area(shape: Shape) f32 {
        return switch (shape) {
            .circle => |r| std.math.pi * r * r,
            .rect => |s| s.w * s.h,
        };
    }
};

pub fn main() !void {
    var ring: Ring(u8, 4) = .{};
    const found = for ("ada", 0..) |c, i| {
        try ring.push(c);
        if (c == 'd') break i;
    } else null;
    std.debug.print("{s}: {d} of {d:0>2}\n", .{ "ring", ring.len, found orelse 0 });

    var row = try db.row(
        \\SELECT name, count(*) FROM users
        \\WHERE age > ?1 -- adults
    , .{18}) orelse return;
    defer row.deinit();
}

test "area" {
    try std.testing.expectEqual(6, Shape.area(.{ .rect = .{ .w = 2, .h = 3 } }));
}
```
