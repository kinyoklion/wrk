# Fonts

Atkinson Calc and Atkinson Calc Mono are modified versions of
[Atkinson Hyperlegible Next](https://github.com/googlefonts/atkinson-hyperlegible-next)
and Atkinson Hyperlegible Mono by the Braille Institute, licensed under the
SIL Open Font License 1.1 (see `OFL.txt`).

They are the fonts of crabcalc, copied unchanged so wrk-gui and the calculator
share their type. Changes from upstream (made by crabcalc's
`tools/build_fonts.py`):

- static instances at the weights the apps use (Next 300–600, Mono 400 and 600)
- a plain zero in place of the slashed one
- renamed families, so they never collide with an installed original
