## examples/article.md, first draft
```text
3 runs: mean (min-max)
Headline                                      8.4/10 (8.3-8.4)         ok  Specific and intriguing; a curious reader in the topic would click
Opening                                       7.5/10 (7.5-7.5)         ok  A strong start: a concrete problem, moment or claim that pulls the reader in
Clarity                                       6.7/10 (6.7-6.7)         MISS (target >= 7)  Clear throughout; terms are explained and each part leads to the next
Read to the end                               7.8/10 (7.7-7.9)         ok  Most interested readers would finish
Opening says what the reader gets             41% yes (40-43)          MISS (target >= 70)
Long stretch with no heading, image or code   37% yes (34-40)          MISS (target <= 30)
Ends with a clear point or next step          97% yes (97-97)          ok
Reads as AI-written                           34% yes (34-35)          ok

Sections (would keep reading /10, clarity /10, wall % yes):
  keep  7.1  clarity  5.7  wall   2%  Why I built jev-review
  keep  6.4  clarity  6.4  wall   1%  Installing jev-review and setting up your key
  keep  7.1  clarity  7.7  wall   1%  Everyday flags: runs, comparisons, headlines, and logs
  keep  6.5  clarity  5.6  wall   1%  Custom rules and scripts: --config and --json
  keep  7.5  clarity  6.9  wall   2%  How to read the output
  keep  5.8  clarity  6.6  wall  32%  Try it on your next draft

MISSED:
  Clarity: 6.7 (target >= 7)
  Opening says what the reader gets: 41 (target >= 70)
  Long stretch with no heading, image or code: 37 (target <= 30)

run 1: input tokens 4,808 · about $0.0002 at $0.042 per million input tokens (output is free)
run 2: input tokens 4,808 · about $0.0002 at $0.042 per million input tokens (output is free)
run 3: input tokens 4,808 · about $0.0002 at $0.042 per million input tokens (output is free)
total: input tokens 14,424 · about $0.0006 at $0.042 per million input tokens (output is free)
```

## after revision
```text
3 runs: mean (min-max)
Headline                                      8.6/10 (8.6-8.6)         ok  Specific and intriguing; a curious reader in the topic would click
Opening                                       7.7/10 (7.7-7.7)         ok  A strong start: a concrete problem, moment or claim that pulls the reader in
Clarity                                       7.1/10 (7.1-7.1)         ok  Clear throughout; terms are explained and each part leads to the next
Read to the end                               7.9/10 (7.8-7.9)         ok  Most interested readers would finish
Opening says what the reader gets             58% yes (57-59)          MISS (target >= 70)
Long stretch with no heading, image or code   38% yes (36-39)          MISS (target <= 30)
Ends with a clear point or next step          97% yes (97-97)          ok
Reads as AI-written                           31% yes (30-32)          ok

Sections (would keep reading /10, clarity /10, wall % yes):
  keep  6.9  clarity  6.7  wall   2%  Why I built jev-review
  keep  6.5  clarity  5.8  wall   1%  Installing jev-review and setting up your key
  keep  7.1  clarity  7.5  wall   1%  Everyday flags: runs, comparisons, headlines, and logs
  keep  6.6  clarity  6.5  wall   1%  Custom rules and scripts: --config and --json
  keep  7.5  clarity  7.1  wall   2%  How to read the output
  keep  5.9  clarity  8.1  wall   2%  Try it on your next draft

MISSED:
  Opening says what the reader gets: 58 (target >= 70)
  Long stretch with no heading, image or code: 38 (target <= 30)

run 1: input tokens 4,832 · about $0.0002 at $0.042 per million input tokens (output is free)
run 2: input tokens 4,832 · about $0.0002 at $0.042 per million input tokens (output is free)
run 3: input tokens 4,832 · about $0.0002 at $0.042 per million input tokens (output is free)
total: input tokens 14,496 · about $0.0006 at $0.042 per million input tokens (output is free)
```

