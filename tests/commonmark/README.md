# CommonMark's spec

`spec.txt` is the [CommonMark spec](https://spec.commonmark.org/0.31.2/), version 0.31.2, by John MacFarlane,
unchanged from [commonmark/commonmark-spec](https://github.com/commonmark/commonmark-spec/blob/0.31.2/spec.txt).

Copyright (C) 2014-16 John MacFarlane. Released under the Creative Commons
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) license, not ada's MIT.

ada's parser tests (`src/doc/parse/tests.rs`) read its 652 examples. It is in no build of ada's, and the `ada-md`
crate leaves it out.

To move to a newer version, replace `spec.txt` with the one of that version's tag, as it is, and change the version
here and the count of examples in the test.
