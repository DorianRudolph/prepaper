# MSC2020

`MSC_2020.csv` is the Mathematics Subject Classification 2020, published
jointly by Mathematical Reviews (American Mathematical Society) and zbMATH
Open, in a corrected copy of <https://msc2020.org/MSC_2020.csv>.

It is licensed under the Creative Commons Attribution-NonCommercial-ShareAlike
4.0 International License (<https://creativecommons.org/licenses/by-nc-sa/4.0/>),
not under the MIT License of the rest of this repository. The corrected copy
is licensed under the same terms.

## Changes from the published file

The published file (SHA-256
`f7c889354c202551fe01f89bad2ae95ccadec4c57ac1f6f9de38bbd658d3c78c`) is
Latin-1 encoded and has `?` in place of letters that Latin-1 lacks. This copy:

1. is converted from Latin-1 to UTF-8, with LF line ends instead of CRLF, and
2. has those letters restored in the following words, in the `text` and
   `description` columns (24 places in 12 entries):
   Łukasiewicz (`?ukasiewicz`), Randić (`Randi?`), Belyĭ (`Bely?`),
   Szegő (`Szeg?`), Nikol'skiĭ (`Nikol'ski?`), Mikusiński (`Mikusi?ski`),
   Kreĭn (`Kre?n`), Nemytskiĭ (`Nemytski?`), Erdős (`Erd?s`), Čech (`?ech`).

Nothing else is changed: the codes, the order of the entries, the format
(tab-separated, quoted fields) and all other text are as published.
SHA-256 of this copy:
`d97a70de3ffb5d4ec953731aadbd29a4c72e2a6d37648e1eabc6f528c1452e0c`.

## Use

prepaper embeds the file and reads the codes and their `text` (see
`src/msc.rs`); the site credits it on its `/licenses` page.
