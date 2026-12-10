# Coding task: a small toolkit module

Write a Python module with these five functions. Use only the standard
library.

1. `to_roman(n)` returns the Roman numeral of `n` as a string, for `n`
   from 1 to 3999. Other values raise `ValueError`.
2. `from_roman(s)` returns the integer of a Roman numeral. It raises
   `ValueError` for an empty string, for other letters, and for a numeral
   that is not in the standard form, for example `IIII` or `IC`.
3. `slugify(text)` returns the text in lower case. Each run of characters
   that are not ASCII letters or digits becomes one hyphen. The result has
   no hyphen at the start or the end.
4. `parse_duration(text)` returns the seconds of a duration such as `90s`,
   `1h30m` or `2h5s`. The units are `h`, `m` and `s`, in this order, each
   at most once. Other text, also an empty string, raises `ValueError`.
5. `wrap(text, width)` returns a list of lines. Each line has whole words,
   separated by one space, and is at most `width` characters long. A word
   longer than `width` is cut into parts of `width` characters. An empty
   text gives an empty list.
