# Halo benchmarks

## v0.2.2: release → text in the field, end to end

**Every number here is from GitHub's shared CI runners [runner], none from real laptops or real rooms.** The weak laptops are simulated on Linux runners (CPU and memory limits).

- What 0.2.2 does: while the key is held, a long take is cut into chunks in the middle of pauses and the speech model transcribes each finished chunk right away (a chunk being transcribed is waited for, never transcribed twice), so at release only the last few seconds are left. Text goes in with a faster typing path, and long text is pasted (the clipboard is put back afterwards). Search boxes, terminals and Google Docs keep their v0.2.1 handling. On the Speed tier the live preview runs less often (3 s every 2 s) so it doesn't hold the speech model when you let go.
- Probe: `halo-bench e2e` (crates/halo-engine/src/bench_e2e.rs) in `.github/workflows/bench.yml`, app defaults (Auto tier, Focus on with an enrolled voice, cleanup Auto). 8 enrolled LibriSpeech speakers × takes of about 3 / 8 / 15 / 30 s × with and without a 1 s pause before release = 64 takes, played in real time with the live preview, Tachys and Focus running. The clock runs from key release until the whole text is visible in a real text field (a GTK TextView on Xvfb + xfwm4 on Linux, a Win32 EDIT control on Windows).
- Runs: v0.2.1 = run 52066077814 (commit 3c12113: the bench on the v0.2.1 engine and v0.2.1 insert); v0.2.2 = run 52076491890 (commit dbfc3dd, the shipped engine). Runner speed varies between runs, so read each row as before/after on the same kind of runner, not as one machine against another.

### Headline: release → text in the field (ms)

| Machine [runner] | v0.2.1 P50 / P80 / P95 | v0.2.2 P50 / P80 / P95 | v0.2.2 takes under 1.5 s | P80 < 1500 ms |
|---|---|---|---|---|
| Linux | 1120 / 2610 / 3476 | **326 / 740 / 1149** | 98 % | yes |
| Windows | 1291 / 3091 / 3918 | **356 / 1075 / 1476** | 95 % | yes |
| Weak laptop, 2 CPUs (simulated) | 2129 / 4981 / 7935 | **556 / 839 / 1216** | 95 % | yes |
| Weak laptop, 1 CPU (simulated, report only) | 2003 / 4857 / 8013 | **342 / 665 / 974** | 100 % | yes |

### Accuracy guards (run 52076491890, all passed)

- Clean LibriSpeech WER (40 clips): Linux 1.49 %, Windows 1.34 %, weak 2-CPU 1.34 %, weak 1-CPU 1.34 % (limit: bench/baseline.json + 0.5 pt).
- Tachys on vs off: identical text on every checked take.
- Short words ("yes", "okay") wrongly dropped by Focus: 0.35 % quiet before the sentence; 0.18 % (0.54 % on weak 2-CPU) after a bystander.
- Focus leak (bystander words in the text, all 288 mixture takes, Normal): Linux 2.93 % (v0.2.1: 2.65 %), Windows 2.87 % (2.98 %), weak 2-CPU 2.87 % (2.43 %). Two v0.2.2 runs agree within 0.05 pt per runner (Linux 2.98 / 2.93, weak 2-CPU 2.82 / 2.87, Windows 2.87 / 2.87). The speech model now hears long mixture takes in chunks, which moves a few word boundaries, so up to about 0.4 pt of this may be real rather than runner noise.

### Per runner
#### Linux: where the time goes (ms, P50 / P80 / P95; 4 logical / 2 physical CPUs, 16 GB)

| stage | v0.2.1 | v0.2.2 |
|---|---|---|
| Release → text in the field | 1120 / 2610 / 3476 | 326 / 740 / 1149 |
| Waiting on the speech model already running at release | 0 / 922 / 2847 | 0 / 0 / 578 |
| Speech model at release | 0 / 1603 / 3111 | 0 / 613 / 1111 |
| Putting the text in (typing / paste until it is all visible) | 110 / 177 / 271 | 16 / 22 / 30 |
| 8 s takes: total | 980 / 1343 / 1728 | 188 / 755 / 1182 |
| 15 s takes: total | 1584 / 1896 / 2446 | 386 / 805 / 940 |
| 30 s takes: total | 3086 / 3507 / 3789 | 316 / 735 / 1620 |
| Takes without a pause before release: total | 1734 / 3064 / 3581 | 626 / 879 / 1318 |

#### Windows: where the time goes (ms, P50 / P80 / P95; 4 logical / 2 physical CPUs, 16 GB)

| stage | v0.2.1 | v0.2.2 |
|---|---|---|
| Release → text in the field | 1291 / 3091 / 3918 | 356 / 1075 / 1476 |
| Waiting on the speech model already running at release | 0 / 1159 / 2898 | 0 / 0 / 670 |
| Speech model at release | 0 / 1533 / 3262 | 0 / 955 / 1447 |
| Putting the text in (typing / paste until it is all visible) | 98 / 529 / 550 | 26 / 57 / 95 |
| 8 s takes: total | 990 / 1292 / 1777 | 228 / 1071 / 1332 |
| 15 s takes: total | 1873 / 2406 / 2770 | 440 / 1292 / 1606 |
| 30 s takes: total | 3518 / 3920 / 4508 | 834 / 1143 / 1511 |
| Takes without a pause before release: total | 1873 / 3489 / 4057 | 834 / 1336 / 1584 |

#### Weak laptop, 2 CPUs (simulated): where the time goes (ms, P50 / P80 / P95; 2 CPUs, 4 GB, Linux runner)

| stage | v0.2.1 | v0.2.2 |
|---|---|---|
| Release → text in the field | 2129 / 4981 / 7935 | 556 / 839 / 1216 |
| Waiting on the speech model already running at release | 260 / 2254 / 5201 | 0 / 172 / 588 |
| Speech model at release | 0 / 2175 / 5975 | 0 / 669 / 930 |
| Putting the text in (typing / paste until it is all visible) | 113 / 180 / 272 | 22 / 45 / 67 |
| 8 s takes: total | 1460 / 2115 / 2356 | 590 / 1012 / 1688 |
| 15 s takes: total | 2536 / 3375 / 3695 | 593 / 850 / 1286 |
| 30 s takes: total | 5587 / 7987 / 8616 | 457 / 758 / 873 |
| Takes without a pause before release: total | 2398 / 5324 / 8388 | 751 / 969 / 1578 |

#### Weak laptop, 1 CPU (simulated, report only): where the time goes (ms, P50 / P80 / P95; 1 CPU, 4 GB, Linux runner)

| stage | v0.2.1 | v0.2.2 |
|---|---|---|
| Release → text in the field | 2003 / 4857 / 8013 | 342 / 665 / 974 |
| Waiting on the speech model already running at release | 186 / 2229 / 5269 | 0 / 0 / 523 |
| Speech model at release | 0 / 2248 / 5974 | 0 / 596 / 820 |
| Putting the text in (typing / paste until it is all visible) | 115 / 201 / 321 | 16 / 17 / 19 |
| 8 s takes: total | 1668 / 1961 / 2379 | 367 / 800 / 1127 |
| 15 s takes: total | 2576 / 3346 / 4083 | 399 / 723 / 978 |
| 30 s takes: total | 5895 / 8054 / 8728 | 267 / 546 / 686 |
| Takes without a pause before release: total | 2527 / 5345 / 8600 | 608 / 770 / 998 |

### Reading the v0.2.2 numbers

- Before, nearly all of the wait was the speech model: either waiting for a whole-take pass that was still running at release, or a full pass after release. Now most of a long take is already transcribed when you let go, so a 30 s take is no slower than an 8 s one.
- Putting the text in dropped from about 110-530 ms to about 15-60 ms (P50-P80).
- Cleanup and Focus measured 0 ms at release up to P95 on every runner with these defaults (Focus embeds its windows while the key is held; the AI cleanup ran on 8 of 64 takes on Linux and Windows and on none on the weak runners).
- The weak 1-CPU runner happened to be faster than the weak 2-CPU one in this run; it's report only.

### Not measured (v0.2.2)

- Real laptops, real microphones, real rooms; macOS.
- Real apps beyond one GTK and one Win32 text field (browsers, Electron apps, Google Docs, terminals): CI checks they still get the v0.2.1 insert path, not their timing.
- Clipboard restore across clipboard managers; very long takes (over 30 s); dictating while the computer is busy with something else.

## v0.2.0: Focus on my voice

**Every number here is from GitHub's shared CI runners [runner], none from real hardware or real rooms.** Bystander speech is simulated by mixing LibriSpeech test-clean recordings (bench/mix, see its README): read speech, studio-clean, one bystander at a time. Real rooms (TV, echo, several people, a far-away mic) will be harder.

- What 0.2.0 does: while the key is held, each closed speech segment is cut into 1.25-2.5 s windows and each window gets a speaker embedding (ERes2Net, the model Halo already uses for speaker ID). On release, windows that don't match the enrolled voice are dropped and the words the speech model put in them are masked out (word timestamps), so other people's sentences never reach your text. Short windows (under 0.6 s, a "yes" or "okay") are never judged on their own; they follow their neighbours. If nothing matches, the dominant voice is kept, so focus never empties a take. It's on when a voice is enrolled (Speakers > Focus on my voice: Relaxed 0.25 / Normal 0.33 / Strict 0.40 cosine).
- Speed tier (2 or fewer logical CPUs): each window is scored on its middle 1 s only ("lite"), about a third less embedding work.
- Probe: `halo-bench mix` (crates/halo-engine/src/bin/halo-bench.rs) in `.github/workflows/bench.yml`: 288 takes; v0.1.9 (no focus) and every setting decided from the same speech-model output. **Leak** = the bystander's words that ended up in the text, % of the bystander's words. **Target WER** = word error rate against the target speaker's own transcript (bystander words count as errors). **False drops** = target words v0.1.9 got right that focus removed. Then a few takes in real time through Tachys (focus on, enrolled profile): on vs off must give the same text.
- Accuracy guards (all must pass): clean LibriSpeech WER (40 clips, the v0.1.9 probe) within +0.5 pt of bench/baseline.json; clean mixture takes no worse than v0.1.9 + 0.5 pt; Tachys on vs off identical text (main probe and focus takes).
- Runs: **51989717770** (commit 60743be, the shipped engine: Linux, weak 2-CPU, weak 1-CPU) and 51981235987 (commit 47c147e: Windows; the full-speed path is unchanged since, only the Speed-tier lite scoring and the bench's lite column were added). Earlier: 51986017045 (78165b8, a rejected lite variant that scored every other window: half the work but 13 % leak, 17 % on interleaved takes). Runner speed varies a lot between runs, so compare columns within a table.

### Headline (Normal, enrolled voice; identical on every runner because the decision is deterministic)

| | v0.1.9 | v0.2.0 Normal | v0.2.0 Speed-tier lite |
|---|---|---|---|
| Bystander words leaked into the text (all 288 takes) | 52.3 % | **2.6 %** | 2.5 % |
| ... bystander talks before/between/after you (interleaved) | 96.1 % | **0.3 %** | 0.6 % |
| ... bystander talks over you at equal loudness (overlap+0) | 22.6 % | 2.2 % | 2.2 % |
| Target WER (all takes) | 33.0 % | **16.3 %** | 17.2 % |
| Target WER, clean takes (no bystander) | 2.02 % | 2.02 % | 2.02 % |
| False drops (all takes) | — | 1.2 % | 2.5 % |
| False drops, short words ("yes", "okay") quiet before the sentence / after a bystander | — | 0.35 % / 0.72 % | 0.35 % / 0.72 % |
| False drops, talking over each other (overlap -5/0/+5 dB) | — | 4.5 / 5.3 / 2.7 % | 9.7 / 9.6 / 7.3 % |

Without an enrolled voice (dominant-voice mode, which the app only uses when Focus is switched On by hand with no voice set up) leak drops 52 → 24 % but false drops are 7 %: enrolling is what makes Focus work, which is why Auto turns it on only once a voice is enrolled.

### Release → text on weak laptops: v0.1.9 vs v0.2.0 (simulated, run 51989717770) [runner]

Same process, same audio (40 LibriSpeech clips + 8 timed takes), v0.2.0 with Focus on (no profile: every window still gets embedded, the worst case for cost).

| ms, P50 / P95 | 2 CPUs v0.1.9 | 2 CPUs v0.2.0 | 1 CPU v0.1.9 | 1 CPU v0.2.0 |
|---|---|---|---|---|
| 1 s pause before release (Tachys) | 25 / 334 | 28 / 299 | 35 / 492 | 38 / 514 |
| No pause (Tachys miss path) | 740 / 1778 | 870 / 1852 | 670 / 1135 | 665 / 1164 |
| Batch, 40 clips: release path total | 907 / 1370 | 1070 / 1540 | 771 / 1172 | 910 / 1358 |
| WER, 40 LibriSpeech clips | 0.89 % | 0.89 % | 0.89 % | 0.89 % |

Focus's embedding cost per take (mixtures, 2 CPUs): full 236 / 401 ms, lite 136 / 239 ms (P50 / P95), most of it spent while the key is still held. On 1 CPU v0.2.0 is level with v0.1.9. On 2 CPUs the no-pause P50 is ~130 ms slower in this run (P95 +4 %); the run before (51986017045, faster runner) had them level (374 vs 374 ms P50). Both runs: Tachys hits 8/8 (6/6 on 1 CPU), Tachys on vs off identical text, WER guard pass.

### Per runner

#### Linux: release → text, v0.1.9 vs v0.2.0 (ms, P50 / P95)

Hardware seen: 4 logical / 2 physical CPUs, 15988 MB RAM; tier **mid** → mode **balanced**. v0.2.0 here runs Focus with no enrolled voice (dominant-voice mode).

| Measure | v0.1.9 | v0.2.0 |
|---|---|---|
| First press after launch (3 fresh launches; median / max) | 413 / 504 | 262 / 494 |
| 1 s pause before release (Tachys), 12 takes | 26 / 139 | 20 / 50 |
| No pause (Tachys miss path) | 640 / 931 | 533 / 1034 |
| Batch, 40 clips: release path total | 548 / 847 | 581 / 864 |
| WER, 40 LibriSpeech clips (673 words) | 0.89 % | 0.89 % |

Tachys hits on paused takes 12/12; Tachys on vs off identical: True. WER guard: baseline 1.34 %, limit 1.84 %, v0.2.0 0.89 % → pass.

#### Linux: speaker mixtures (288 takes)

| Take kind | v0.1.9 (no focus) | Relaxed | **Normal** | Strict | Normal, Speed-tier lite | No voice enrolled (dominant) |
|---|---|---|---|---|---|---|
| clean | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 |
| interleaved | 96.1 / 53.3 / 0.0 | 2.8 / 2.6 / 0.0 | 0.3 / 1.3 / 0.0 | 0.0 / 1.1 / 0.0 | 0.6 / 1.4 / 0.0 | 30.9 / 18.3 / 11.9 |
| overlap+0 | 22.6 / 43.0 / 0.0 | 5.5 / 35.3 / 2.5 | 2.2 / 37.1 / 5.3 | 2.2 / 37.1 / 5.3 | 2.2 / 39.9 / 9.6 | 18.0 / 47.6 / 14.7 |
| overlap+5 | 20.2 / 28.7 / 0.0 | 7.2 / 23.2 / 2.0 | 6.3 / 23.7 / 2.7 | 4.4 / 26.3 / 6.6 | 5.5 / 26.8 / 7.3 | 12.7 / 28.5 / 5.5 |
| overlap-5 | 28.2 / 57.0 / 0.0 | 5.2 / 51.5 / 3.0 | 3.6 / 52.0 / 4.5 | 3.6 / 52.4 / 5.2 | 3.3 / 54.4 / 9.7 | 25.7 / 64.0 / 22.7 |
| short-after | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 |
| short-after-other | 94.2 / 63.5 / 0.0 | 2.5 / 7.6 / 0.7 | 0.6 / 7.0 / 0.7 | 0.0 / 7.0 / 0.7 | 0.8 / 7.0 / 0.7 | 30.7 / 25.8 / 12.6 |
| short-alone | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 |
| short-quiet | 0.0 / 4.4 / 0.0 | 0.0 / 4.4 / 0.0 | 0.0 / 4.4 / 0.3 | 0.0 / 4.9 / 0.9 | 0.0 / 4.4 / 0.3 | 0.0 / 4.4 / 0.0 |
| **all** | 52.3 / 33.0 / 0.0 | 4.6 / 16.2 / 0.8 | 2.6 / 16.3 / 1.2 | 2.0 / 16.6 / 1.8 | 2.5 / 17.2 / 2.5 | 23.6 / 24.3 / 7.2 |

Cells: leaked other-voice words % / target WER % / false drops % (target words v0.1.9 got right that focus removed). Gate cost (embedding pass, full / lite): 139 / 249 / 87 / 154 ms. Real-time takes through Tachys with the enrolled profile: release → text median 180 ms after a 1 s pause, 951 ms with no pause; Tachys on vs off mismatches: 0. Guard failures: none.

#### Linux-weak2: release → text, v0.1.9 vs v0.2.0 (ms, P50 / P95)

Hardware seen: 2 logical / 2 physical CPUs (simulated), 4096 MB RAM; tier **low** → mode **speed**. v0.2.0 here runs Focus with no enrolled voice (dominant-voice mode), Speed-tier lite scoring.

| Measure | v0.1.9 | v0.2.0 |
|---|---|---|
| First press after launch (3 fresh launches; median / max) | 2452 / 2577 | 2999 / 3344 |
| 1 s pause before release (Tachys), 8 takes | 25 / 334 | 28 / 299 |
| No pause (Tachys miss path) | 740 / 1778 | 870 / 1852 |
| Batch, 40 clips: release path total | 907 / 1370 | 1070 / 1540 |
| WER, 40 LibriSpeech clips (673 words) | 0.89 % | 0.89 % |

Tachys hits on paused takes 8/8; Tachys on vs off identical: True. WER guard: baseline 1.34 %, limit 1.84 %, v0.2.0 0.89 % → pass.

#### Linux-weak2: speaker mixtures (288 takes)

| Take kind | v0.1.9 (no focus) | Relaxed | **Normal** | Strict | Normal, Speed-tier lite | No voice enrolled (dominant) |
|---|---|---|---|---|---|---|
| clean | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 |
| interleaved | 96.1 / 53.3 / 0.0 | 2.8 / 2.6 / 0.0 | 0.3 / 1.3 / 0.0 | 0.0 / 1.1 / 0.0 | 0.6 / 1.4 / 0.0 | 30.9 / 18.3 / 11.9 |
| overlap+0 | 22.6 / 43.0 / 0.0 | 5.5 / 35.3 / 2.5 | 2.2 / 37.1 / 5.3 | 2.2 / 37.1 / 5.3 | 2.2 / 39.9 / 9.6 | 18.0 / 47.6 / 14.7 |
| overlap+5 | 20.2 / 28.7 / 0.0 | 7.2 / 23.2 / 2.0 | 6.3 / 23.7 / 2.7 | 4.4 / 26.3 / 6.6 | 5.5 / 26.8 / 7.3 | 12.7 / 28.5 / 5.5 |
| overlap-5 | 28.2 / 57.0 / 0.0 | 5.2 / 51.5 / 3.0 | 3.6 / 52.0 / 4.5 | 3.6 / 52.4 / 5.2 | 3.3 / 54.4 / 9.7 | 25.7 / 64.0 / 22.7 |
| short-after | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 | 0.0 / 6.6 / 0.0 |
| short-after-other | 94.2 / 63.5 / 0.0 | 2.5 / 7.6 / 0.7 | 0.6 / 7.0 / 0.7 | 0.0 / 7.0 / 0.7 | 0.8 / 7.0 / 0.7 | 30.7 / 25.8 / 12.6 |
| short-alone | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 |
| short-quiet | 0.0 / 4.4 / 0.0 | 0.0 / 4.4 / 0.0 | 0.0 / 4.4 / 0.3 | 0.0 / 4.9 / 0.9 | 0.0 / 4.4 / 0.3 | 0.0 / 4.4 / 0.0 |
| **all** | 52.3 / 33.0 / 0.0 | 4.6 / 16.2 / 0.8 | 2.6 / 16.3 / 1.2 | 2.0 / 16.6 / 1.8 | 2.5 / 17.2 / 2.5 | 23.6 / 24.3 / 7.2 |

Cells: leaked other-voice words % / target WER % / false drops % (target words v0.1.9 got right that focus removed). Gate cost (embedding pass, full / lite): 236 / 401 / 136 / 238 ms. Real-time takes through Tachys with the enrolled profile: release → text median 1265 ms after a 1 s pause, 2116 ms with no pause; Tachys on vs off mismatches: 0. Guard failures: none.

#### Linux-weak1: release → text, v0.1.9 vs v0.2.0 (ms, P50 / P95)

Hardware seen: 1 logical / 1 physical CPUs (simulated), 4096 MB RAM; tier **low** → mode **speed**. v0.2.0 here runs Focus with no enrolled voice (dominant-voice mode), Speed-tier lite scoring.

| Measure | v0.1.9 | v0.2.0 |
|---|---|---|
| First press after launch (3 fresh launches; median / max) | 1407 / 1483 | 1466 / 1510 |
| 1 s pause before release (Tachys), 6 takes | 35 / 492 | 38 / 514 |
| No pause (Tachys miss path) | 670 / 1135 | 665 / 1164 |
| Batch, 40 clips: release path total | 771 / 1172 | 910 / 1358 |
| WER, 40 LibriSpeech clips (673 words) | 0.89 % | 0.89 % |

Tachys hits on paused takes 6/6; Tachys on vs off identical: True. WER guard: baseline 1.34 %, limit 1.84 %, v0.2.0 0.89 % → pass.

#### Windows: release → text, v0.1.9 vs v0.2.0 (ms, P50 / P95)

Hardware seen: 4 logical / 2 physical CPUs, 16378 MB RAM; tier **mid** → mode **balanced**. v0.2.0 here runs Focus with no enrolled voice (dominant-voice mode).

| Measure | v0.1.9 | v0.2.0 |
|---|---|---|
| First press after launch (3 fresh launches; median / max) | 846 / 1624 | 751 / 1107 |
| 1 s pause before release (Tachys), 12 takes | 32 / 526 | 27 / 426 |
| No pause (Tachys miss path) | 812 / 995 | 702 / 1381 |
| Batch, 40 clips: release path total | 666 / 914 | 655 / 971 |
| WER, 40 LibriSpeech clips (673 words) | 0.74 % | 0.74 % |

Tachys hits on paused takes 12/12; Tachys on vs off identical: True. WER guard: baseline 1.49 %, limit 1.99 %, v0.2.0 0.74 % → pass.

#### Windows: speaker mixtures (288 takes)

| Take kind | v0.1.9 (no focus) | Relaxed | **Normal** | Strict | No voice enrolled (dominant) |
|---|---|---|---|---|---|
| clean | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 | 0.0 / 2.0 / 0.0 |
| interleaved | 96.1 / 53.3 / 0.0 | 2.8 / 2.6 / 0.0 | 0.3 / 1.3 / 0.0 | 0.0 / 1.1 / 0.0 | 30.9 / 18.3 / 11.9 |
| overlap+0 | 24.3 / 43.0 / 0.0 | 5.8 / 34.9 / 2.2 | 2.8 / 36.8 / 5.8 | 2.8 / 36.8 / 5.8 | 18.5 / 47.6 / 14.5 |
| overlap+5 | 20.7 / 28.9 / 0.0 | 7.7 / 24.1 / 2.1 | 6.6 / 24.3 / 2.8 | 4.7 / 26.6 / 6.4 | 13.3 / 29.4 / 5.5 |
| overlap-5 | 30.7 / 56.8 / 0.0 | 6.1 / 50.7 / 2.9 | 3.3 / 51.6 / 5.2 | 3.3 / 52.0 / 5.9 | 28.2 / 64.0 / 23.2 |
| short-after | 0.0 / 6.1 / 0.0 | 0.0 / 6.1 / 0.0 | 0.0 / 6.1 / 0.0 | 0.0 / 6.1 / 0.0 | 0.0 / 6.1 / 0.0 |
| short-after-other | 94.5 / 63.7 / 0.0 | 2.5 / 7.3 / 0.5 | 0.6 / 6.6 / 0.5 | 0.0 / 6.6 / 0.5 | 30.7 / 25.8 / 12.4 |
| short-alone | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 | 0.0 / 51.1 / 0.0 |
| short-quiet | 0.0 / 4.6 / 0.0 | 0.0 / 4.6 / 0.0 | 0.0 / 4.6 / 0.3 | 0.0 / 5.1 / 0.9 | 0.0 / 4.6 / 0.0 |
| **all** | 53.3 / 33.0 / 0.0 | 5.0 / 16.1 / 0.7 | 2.7 / 16.2 / 1.3 | 2.1 / 16.5 / 1.8 | 24.3 / 24.4 / 7.2 |

Cells: leaked other-voice words % / target WER % / false drops % (target words v0.1.9 got right that focus removed). Gate cost (embedding pass, full / lite): 0 / 0 / — ms. Real-time takes through Tachys with the enrolled profile: release → text median 142 ms after a 1 s pause, 972 ms with no pause; Tachys on vs off mismatches: 0. Guard failures: none.

### Reading the v0.2.0 numbers

- The mixtures use read audiobook speech mixed digitally. Overlap takes are hard for the speech model itself (target WER 24-57 % even before focus): focus removes the bystander's words but can't recover the target words the speech model never heard.
- "Real-time takes" on 2-CPU runners can take over a second even on a Tachys hit: mixture takes are long (8-15 s) and the speculative pass is still running at release.
- Focus never empties a take: when nothing matches the enrolled voice it keeps the dominant voice.

### Not measured (v0.2.0)

- Real rooms, real microphones, real laptops; more than one bystander at once; TV/music.
- The enrollment flow and the Speakers page setting in the running app (CI only checks the app builds, starts and types; no dictation with a second voice).
- Profile adaptation over many takes (it only adapts from windows scoring >= the adapt threshold).

## Earlier: v0.1.9 vs v0.1.8, speed on weak computers

**Every number here is from GitHub's shared CI runners [runner], none from real hardware.** The "weak laptop" rows are a simulation on a Linux runner: the process is pinned to 2 CPUs (or 1) with `taskset`, capped at 3.5 GB of memory with no swap (a systemd scope; the A/B probe, which holds both versions' models in one process, gets 2 x 3.5 GB), and told it has 2 (or 1) cores and 4 GB (`HALO_CORES`, `HALO_RAM_MB`). Runner CPUs are fast per core, so a real low-end laptop will be slower in absolute terms; the before/after ratio is the useful part.

- Probe: `halo-bench` (crates/halo-engine/src/bin/halo-bench.rs) in `.github/workflows/bench.yml`; the v0.1.8 path ("before") and the v0.1.9 path ("after") run in the same process from the same audio (40 LibriSpeech test-clean clips, 673 words), plus fresh-process first presses.
- v0.1.9 picks its mode from the hardware check: the weak laptops come out **Low → Speed** (rule-based cleanup, no speaker ID at release, cleanup model never loaded); the 2-core/4-thread runners come out **Mid → Balanced** (LLM only inside a 1 s budget).
- Accuracy guard: WER must stay within 0.5 points of bench/baseline.json (v0.1.8 path: 1.34 % Linux, 1.49 % Windows). Tachys on vs off must give identical text.
- Runs: **51872079941** (commit fc3837b, the shipped engine code: Linux, Windows, weak 2-CPU) and 51864749000 (commit 2d2073d: weak 1-CPU; later commits only changed the cleanup model's threads on machines with 2+ physical cores and how Balanced waits on a background cleanup, none of which runs in Speed mode). Earlier A/B runs on the same branch: 51868587030 (1c45095). Runner speed varied a lot between runs (the weak 2-CPU v0.1.8 numbers differ ~2x between them), so compare columns within a table.

### Weak laptop, 2 CPUs, 4 GB (Linux runner, simulated) [runner]

Hardware seen: 2 logical / 2 physical CPUs (simulated: HALO_CORES + taskset pin + memory cap), 4096 MB RAM. v0.1.9 tier **low** → mode **speed**; speaker ID at release: False. Threads: v0.1.8 STT 2 / LLM 2; v0.1.9 STT 2 / LLM 2.
Warm-up hardware check (v0.1.9): speech model 0.368x real time; LLM {"decode_ms_per_token": 62.61873885287357, "measured": false, "prompt_ms_per_token": 28.46306311494253}.

| Measure (ms, P50 / P95) | v0.1.8 | v0.1.9 |
|---|---|---|
| First press after launch, release → text (3 fresh launches; median / max) | 3504 / 3822 | 1656 / 2241 |
| Launch → all models ready (median) | 16478 | 15118 |
| Release → text, 1 s pause before release (Tachys), 8 takes | 222 / 1449 | **35 / 489** |
| Release → text, no pause (Tachys miss path) | 1160 / 2418 | **743 / 1287** |
| Release → text, 1 s pause, Tachys off | — | 1162 / 1846 |
| LLM forced on (4 takes), 1 s pause: v0.1.8 vs v0.1.9 Quality | 4036 / 6387 | 3770 / 5862 |
| ... same, v0.1.9 in its own mode (speed) | — | **158 / 310** |
| LLM forced on, no pause: v0.1.8 vs v0.1.9 Quality | 4846 / 8464 | 4752 / 6863 |
| ... same, v0.1.9 in its own mode (speed) | — | **1040 / 1674** |
| ... v0.1.9 speed: LLM fell back to rule text (budget) | — | 0/8 takes |
| LLM stage when forced (v0.1.8 vs v0.1.9 Quality) | 0 / 5441 | 0 / 5565 |
| Stage after release, no-pause takes: STT (Parakeet) | 1145 / 2509 | 797 / 1555 |
| Stage after release, no-pause takes: Speaker ID | 418 / 810 | 0 / 0 |
| Stage after release, no-pause takes: LLM cleanup | 0 / 0 | 0 / 0 |
| Batch (40 clips): release path total | 1341 / 1819 | 891 / 1344 |
| Batch: LLM ran on | 1/40 | 0/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 1.34 % | **0.89 %** |

Tachys hits on paused takes: 8/8; Tachys on vs off identical text: True; with LLM forced (Quality): True. Accuracy guard: baseline 1.34 %, limit 1.84 %, v0.1.9 0.89 % → pass.

Cleanup set, qwen2.5-1.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 2268 / 2958 | 4.1 % | — |
| v0.1.9 decoding (Quality) | 2276 / 2945 | 4.1 % | — |
| v0.1.9 Balanced (1 s budget) | 0 / 0 | 4.1 % | 37 |

### Weak laptop, 1 CPU, 4 GB (Linux runner, simulated; run 51864749000) [runner]

Hardware seen: 1 logical / 1 physical CPUs (simulated: HALO_CORES + taskset pin + memory cap), 4096 MB RAM. v0.1.9 tier **low** → mode **speed**; speaker ID at release: False. Threads: v0.1.8 STT 1 / LLM 2; v0.1.9 STT 1 / LLM 1.
Warm-up hardware check (v0.1.9): speech model 0.203x real time; LLM {"decode_ms_per_token": 70.14855242114942, "measured": false, "prompt_ms_per_token": 31.88570564597701}.

| Measure (ms, P50 / P95) | v0.1.8 | v0.1.9 |
|---|---|---|
| First press after launch, release → text (3 fresh launches; median / max) | 4723 / 4892 | 2163 / 2785 |
| Launch → all models ready (median) | 19866 | 18033 |
| Release → text, 1 s pause before release (Tachys), 6 takes | 232 / 1556 | **35 / 733** |
| Release → text, no pause (Tachys miss path) | 1100 / 2666 | **777 / 1744** |
| Release → text, 1 s pause, Tachys off | — | 1215 / 1610 |
| LLM forced on (3 takes), 1 s pause: v0.1.8 vs v0.1.9 Quality | 63689 / 105948 | 3651 / 5611 |
| ... same, v0.1.9 in its own mode (speed) | — | **236 / 384** |
| LLM forced on, no pause: v0.1.8 vs v0.1.9 Quality | 63386 / 107032 | 4673 / 6541 |
| ... same, v0.1.9 in its own mode (speed) | — | **1230 / 1353** |
| ... v0.1.9 speed: LLM fell back to rule text (budget) | — | 0/6 takes |
| LLM stage when forced (v0.1.8 vs v0.1.9 Quality) | 0 / 104846 | 0 / 3100 |
| Stage after release, no-pause takes: STT (Parakeet) | 1084 / 2683 | 822 / 1779 |
| Stage after release, no-pause takes: Speaker ID | 448 / 818 | 0 / 0 |
| Stage after release, no-pause takes: LLM cleanup | 0 / 0 | 0 / 0 |
| Batch (40 clips): release path total | 1339 / 1890 | 930 / 1402 |
| Batch: LLM ran on | 1/40 | 0/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 1.19 % | **0.74 %** |

Tachys hits on paused takes: 6/6; Tachys on vs off identical text: True; with LLM forced (Quality): True. Accuracy guard: baseline 1.34 %, limit 1.84 %, v0.1.9 0.74 % → pass.

Cleanup set, qwen2.5-1.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 35120 / 51557 | 4.1 % | — |
| v0.1.9 decoding (Quality) | 2276 / 2848 | 4.1 % | — |
| v0.1.9 Balanced (1 s budget) | 0 / 0 | 4.1 % | 37 |

### Linux runner (4 logical / 2 physical CPUs, 16 GB) [runner]

Hardware seen: 4 logical / 2 physical CPUs, 15988 MB RAM. v0.1.9 tier **mid** → mode **balanced**; speaker ID at release: True. Threads: v0.1.8 STT 2 / LLM 2; v0.1.9 STT 2 / LLM 2.
Warm-up hardware check (v0.1.9): speech model 0.067x real time; LLM {"decode_ms_per_token": 23.75644516919541, "measured": false, "prompt_ms_per_token": 10.798384167816094}.

| Measure (ms, P50 / P95) | v0.1.8 | v0.1.9 |
|---|---|---|
| First press after launch, release → text (3 fresh launches; median / max) | 33 / 33 | 57 / 396 |
| Launch → all models ready (median) | 6421 | 6279 |
| Release → text, 1 s pause before release (Tachys), 12 takes | 23 / 39 | **28 / 38** |
| Release → text, no pause (Tachys miss path) | 358 / 483 | **333 / 428** |
| Release → text, 1 s pause, Tachys off | — | 379 / 441 |
| LLM forced on (6 takes), 1 s pause: v0.1.8 vs v0.1.9 Quality | 543 / 1196 | 507 / 1286 |
| ... same, v0.1.9 in its own mode (balanced) | — | **59 / 843** |
| LLM forced on, no pause: v0.1.8 vs v0.1.9 Quality | 1336 / 2213 | 1375 / 2324 |
| ... same, v0.1.9 in its own mode (balanced) | — | **271 / 493** |
| ... v0.1.9 balanced: LLM fell back to rule text (budget) | — | 8/12 takes |
| LLM stage when forced (v0.1.8 vs v0.1.9 Quality) | 0 / 1760 | 0 / 1845 |
| Press after 30 s idle, no pause (single take) | 380 | 332 |
| Stage after release, no-pause takes: STT (Parakeet) | 383 / 502 | 391 / 489 |
| Stage after release, no-pause takes: Speaker ID | 132 / 199 | 121 / 196 |
| Stage after release, no-pause takes: LLM cleanup | 0 / 0 | 0 / 0 |
| Batch (40 clips): release path total | 335 / 488 | 334 / 464 |
| Batch: LLM ran on | 1/40 | 1/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 1.34 % | **1.49 %** |

Tachys hits on paused takes: 12/12; Tachys on vs off identical text: True; with LLM forced (Quality): True. Accuracy guard: baseline 1.34 %, limit 1.84 %, v0.1.9 1.49 % → pass.

Cleanup set, qwen2.5-0.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 410 / 500 | 3.4 % | — |
| v0.1.9 decoding (Quality) | 404 / 499 | 3.4 % | — |
| v0.1.9 Balanced (1 s budget) | 414 / 506 | 3.4 % | 0 |

Cleanup set, qwen2.5-1.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 754 / 959 | 4.1 % | — |
| v0.1.9 decoding (Quality) | 786 / 991 | 4.1 % | — |
| v0.1.9 Balanced (1 s budget) | 0 / 804 | 4.6 % | 29 |

### Windows runner (4 logical / 2 physical CPUs, 16 GB) [runner]

Hardware seen: 4 logical / 2 physical CPUs, 16378 MB RAM. v0.1.9 tier **mid** → mode **balanced**; speaker ID at release: True. Threads: v0.1.8 STT 2 / LLM 2; v0.1.9 STT 2 / LLM 2.
Warm-up hardware check (v0.1.9): speech model 0.063x real time; LLM {"decode_ms_per_token": 18.713342620689655, "measured": false, "prompt_ms_per_token": 8.506064827586206}.

| Measure (ms, P50 / P95) | v0.1.8 | v0.1.9 |
|---|---|---|
| First press after launch, release → text (3 fresh launches; median / max) | 22 / 34 | 37 / 39 |
| Launch → all models ready (median) | 4910 | 4895 |
| Release → text, 1 s pause before release (Tachys), 12 takes | 14 / 81 | **19 / 35** |
| Release → text, no pause (Tachys miss path) | 335 / 692 | **327 / 677** |
| Release → text, 1 s pause, Tachys off | — | 370 / 531 |
| LLM forced on (6 takes), 1 s pause: v0.1.8 vs v0.1.9 Quality | 587 / 1224 | 552 / 1219 |
| ... same, v0.1.9 in its own mode (balanced) | — | **528 / 729** |
| LLM forced on, no pause: v0.1.8 vs v0.1.9 Quality | 1351 / 2560 | 1373 / 2243 |
| ... same, v0.1.9 in its own mode (balanced) | — | **290 / 684** |
| ... v0.1.9 balanced: LLM fell back to rule text (budget) | — | 7/12 takes |
| LLM stage when forced (v0.1.8 vs v0.1.9 Quality) | 0 / 1108 | 0 / 1804 |
| Press after 30 s idle, no pause (single take) | 397 | 370 |
| Stage after release, no-pause takes: STT (Parakeet) | 392 / 689 | 369 / 581 |
| Stage after release, no-pause takes: Speaker ID | 120 / 238 | 114 / 194 |
| Stage after release, no-pause takes: LLM cleanup | 0 / 0 | 0 / 0 |
| Batch (40 clips): release path total | 361 / 502 | 348 / 494 |
| Batch: LLM ran on | 1/40 | 1/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 1.49 % | **1.34 %** |

Tachys hits on paused takes: 12/12; Tachys on vs off identical text: True; with LLM forced (Quality): True. Accuracy guard: baseline 1.49 %, limit 1.99 %, v0.1.9 1.34 % → pass.

Cleanup set, qwen2.5-0.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 438 / 532 | 3.7 % | — |
| v0.1.9 decoding (Quality) | 442 / 535 | 3.7 % | — |
| v0.1.9 Balanced (1 s budget) | 438 / 547 | 3.7 % | 0 |

Cleanup set, qwen2.5-1.5b-instruct-q4_k_m.gguf (48 dictation-style sentences; cleanup WER vs a hand-written good cleanup; LLM ran on the 37 the gate picked):

| Variant | ms P50 / P95 | cleanup WER | budget fallbacks |
|---|---|---|---|
| Rule-based only (Speed) | 0 / 0 | 4.1 % | — |
| v0.1.8 decoding | 751 / 1020 | 3.2 % | — |
| v0.1.9 decoding (Quality) | 737 / 971 | 3.2 % | — |
| v0.1.9 Balanced (1 s budget) | 0 / 775 | 3.7 % | 29 |

### Reading the v0.1.9 numbers

- On the simulated weak laptops v0.1.9 is in Speed mode. 2 CPUs: release → text with no pause before release 1.16 s → 0.74 s P50 (P95 2.4 → 1.3 s), with a pause 0.22 s → 0.035 s, first press after launch 3.5 s → 1.7 s. 1 CPU: no pause 1.1 → 0.8 s, first press 4.7 → 2.2 s. Speaker ID no longer runs at release on 2-core machines (the live chip names the voice), which is most of the speech-stage gain.
- "Cleanup takes ages": when cleanup ran on the 1-CPU simulation, v0.1.8 took **64 s P50** per take (its cleanup model always used at least 2 threads, so on one core they fought each other). v0.1.9 Quality takes 3.7 s there, and Speed (the auto choice) inserts the rule-based text at once (0.24 s with a pause before release, 1.2 s without).
- Balanced on the 2c/4t runners: with the LLM forced on, release → text with no pause 1.34 s → 0.27-0.29 s P50, and with a pause 0.54-0.59 s → 0.06 s (Linux) / 0.53 s (Windows, where the model more often fits the 1 s budget and runs). When the estimate says it won't fit (8/12 and 7/12 forced takes), the rule-based text goes in at once; a background cleanup still running at release is only waited for if what's left fits the budget.
- Rule-based cleanup now collapses stutters ("can you can you", "the, the"): its cleanup WER on the 48-sentence set is 4.1 %, level with the 1.5B model (4.1 %) and a little behind 0.5B (3.4-3.7 %). Cleanup WER is word-level; end punctuation is added later by the grammar pass.
- LibriSpeech WER stayed inside the guard everywhere: Linux 1.34 → 1.49 % (+0.15), Windows 1.49 → 1.34 %, weak 2-CPU 1.34 → 0.89 %, weak 1-CPU 1.19 → 0.74 %. Tachys on vs off gave identical text in every run. LibriSpeech is clean read speech; this isn't evidence about messy real dictation.
- Not changed: Parakeet's encoder was already int8 (since v0.1.0). Incremental encoding while the key is held was not attempted.
- An earlier A/B (run 51864749000) had the cleanup model on every logical CPU; on the 2c/4t runners that made the first press after launch about 0.7 s slower (it contended with the speech model while loading), so v0.1.9 uses physical cores.

### Not measured (v0.1.9)

- Real hardware, including Daniel's laptop. The hardware tier thresholds come from runner timings.
- Memory pressure beyond the cap (swap, other apps open), thermal throttling, slow disks (model load from a hard drive).
- Insert time, and Windows microphone numbers (cpal crashes on the runner without an audio device).

---

## Earlier: v0.1.7 vs v0.1.6

How fast v0.1.7 turns a dictation into text compared with v0.1.6, and whether it got less accurate doing it.

**Every number here is from GitHub's shared CI runners, marked [runner]. None is from real hardware.** Runners are small (4 logical / 2 physical CPUs; the Linux one is an AMD EPYC 7763 slice) and noisy: the v0.1.6 path measured 1.6-1.9x slower in this run than in the first A/B run on the same code. Compare columns within one table, not across runs or against your own PC.

### How it was measured

- Probe: `halo-bench` (crates/halo-engine/src/bin/halo-bench.rs), run by `.github/workflows/bench.yml` on `windows-latest` and `ubuntu-22.04`. It drives the real engine (Parakeet TDT 0.6B v2 int8, ERes2Net speaker ID, Qwen 2.5 1.5B Q4_K_M cleanup, punctuation pass) from audio files, with the v0.1.6 path ("legacy") and the v0.1.7 path ("new") in the same process, and times each stage.
- Audio: 40 LibriSpeech test-clean clips (673 words, bench/librispeech). "Takes" replay clips as a held key, with and without a 1 s pause before release (the pause is what lets Tachys finish early).
- Accuracy guard: word error rate on the 40 clips against bench/baseline.json (v0.1.6's own WER, baseline run 51261262892). The run fails if v0.1.7 is more than 0.5 points worse.
- Runs: baseline 51261262892 (v0.1.6 path only), first A/B 51262464950, results below from **51270352489** (commit 6a08465). Tables generated by mkbench.py from that run's bench-Windows / bench-Linux artifacts.

### Results

#### Windows runner [runner]

Threads: v0.1.6 STT 4 / LLM 4; v0.1.7 STT 2 / LLM 2 (4 logical, 2 physical CPUs).

| Measure (ms, P50 / P95) | v0.1.6 | v0.1.7 |
|---|---|---|
| First press after launch, release → text (3 fresh launches each; median / max) | 9601 / 12720 | 1081 / 1493 |
| Launch → all models ready (median) | 13197 | 9389 |
| Release → text, 1 s pause before release (Tachys hit), 12 takes | 3308 / 4887 | **20 / 241** |
| Release → text, no pause (Tachys miss path) | 3018 / 4709 | 942 / 1264 |
| Release → text, 1 s pause, Tachys off | 3308 / 4887 | 794 / 1816 |
| Release → text with the LLM forced on (6 takes), 1 s pause: Tachys on vs off | — | **2611 / 3968** vs 2930 / 5817 |
| ... same, no pause | — | 2927 / 4964 |
| Press after 30 s idle, no pause (single take) | 3845 | 1215 |
| Stage: VAD (canonical tail, at release) | — | 2.4 / 3.4 |
| Stage after release, no-pause takes: STT (Parakeet) | 995 / 1722 | 940 / 1794 |
| Stage after release, no-pause takes: Speaker ID (ERes2Net) | 204 / 250 | 195 / 272 |
| Stage after release, no-pause takes: LLM cleanup (Qwen 1.5B) | 1994 / 3229 | 0.0 / 0.0 |
| Stage after release, no-pause takes: Punctuation/grammar | 0.0 / 0.0 | 0.0 / 0.0 |
| Batch (40 clips): release path total | 2959 / 5664 | 772 / 1204 |
| Batch: LLM ran on | 40/40 | 1/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 5.50 % | **1.49 %** |

Tachys hits on paused takes: 12/12; Tachys on vs off identical text: True; with LLM forced: True. Accuracy guard: {'baseline_wer': 5.5, 'legacy_same_run_wer': 5.5, 'limit': 6.0, 'new_wer': 1.49, 'pass': True}.

Cleanup text set (qwen2.5-0.5b-instruct-q4_k_m.gguf): v0.1.6 760 / 972 ms (cleanup WER 7.0 %), v0.1.7 threads 887 / 1189 ms, v0.1.7 + gate 842 / 1170 ms (LLM ran 8/12, cleanup WER 7.0 %); same output 12/12.

Cleanup text set (qwen2.5-1.5b-instruct-q4_k_m.gguf): v0.1.6 1452 / 1826 ms (cleanup WER 4.4 %), v0.1.7 threads 1726 / 2286 ms, v0.1.7 + gate 1549 / 2301 ms (LLM ran 8/12, cleanup WER 4.4 %); same output 12/12.

LLM grid (cleanup text set, 12 inputs; first six lines Qwen 2.5 1.5B, last six 0.5B; "lookahead" = prompt-lookup draft length, 0 = off):
```
llm threads 4 lookahead 0: p50 1394 p95 1841 ms, decode steps 204, drafted 0, accepted 0, same as first 12/12
llm threads 4 lookahead 4: p50 1331 p95 1723 ms, decode steps 61, drafted 204, accepted 119, same as first 12/12
llm threads 4 lookahead 10: p50 1827 p95 2346 ms, decode steps 49, drafted 368, accepted 131, same as first 12/12
llm threads 2 lookahead 0: p50 1718 p95 2277 ms, decode steps 204, drafted 0, accepted 0, same as first 12/12
llm threads 2 lookahead 4: p50 1523 p95 1961 ms, decode steps 61, drafted 204, accepted 116, same as first 11/12
llm threads 2 lookahead 10: p50 2061 p95 2662 ms, decode steps 49, drafted 368, accepted 131, same as first 12/12
llm threads 4 lookahead 0: p50 754 p95 952 ms, decode steps 198, drafted 0, accepted 0, same as first 12/12
llm threads 4 lookahead 4: p50 815 p95 1023 ms, decode steps 58, drafted 192, accepted 116, same as first 12/12
llm threads 4 lookahead 10: p50 1027 p95 1291 ms, decode steps 45, drafted 335, accepted 129, same as first 12/12
llm threads 2 lookahead 0: p50 880 p95 1172 ms, decode steps 198, drafted 0, accepted 0, same as first 12/12
llm threads 2 lookahead 4: p50 906 p95 1168 ms, decode steps 58, drafted 192, accepted 116, same as first 12/12
llm threads 2 lookahead 10: p50 1130 p95 1429 ms, decode steps 45, drafted 335, accepted 129, same as first 12/12
```


#### Linux runner [runner]

Threads: v0.1.6 STT 4 / LLM 4; v0.1.7 STT 2 / LLM 2 (4 logical, 2 physical CPUs).

| Measure (ms, P50 / P95) | v0.1.6 | v0.1.7 |
|---|---|---|
| First press after launch, release → text (3 fresh launches each; median / max) | 10982 / 11285 | 1255 / 1560 |
| Launch → all models ready (median) | 14864 | 9940 |
| Release → text, 1 s pause before release (Tachys hit), 12 takes | 5322 / 7329 | **36 / 271** |
| Release → text, no pause (Tachys miss path) | 5058 / 6768 | 952 / 1374 |
| Release → text, 1 s pause, Tachys off | 5322 / 7329 | 1015 / 1452 |
| Release → text with the LLM forced on (6 takes), 1 s pause: Tachys on vs off | — | **2283 / 3992** vs 3300 / 5009 |
| ... same, no pause | — | 3313 / 5054 |
| Press after 30 s idle, no pause (single take) | 5583 | 889 |
| Stage: VAD (canonical tail, at release) | — | 1.8 / 4.8 |
| Stage after release, no-pause takes: STT (Parakeet) | 1533 / 2758 | 925 / 1419 |
| Stage after release, no-pause takes: Speaker ID (ERes2Net) | 561 / 826 | 207 / 427 |
| Stage after release, no-pause takes: LLM cleanup (Qwen 1.5B) | 2725 / 3821 | 0.0 / 0.0 |
| Stage after release, no-pause takes: Punctuation/grammar | 0.0 / 0.0 | 0.0 / 0.0 |
| Batch (40 clips): release path total | 3999 / 5398 | 828 / 1241 |
| Batch: LLM ran on | 40/40 | 1/40 |
| **WER, 40 LibriSpeech clips (673 words)** | 4.90 % | **1.34 %** |

Tachys hits on paused takes: 12/12; Tachys on vs off identical text: True; with LLM forced: True. Accuracy guard: {'baseline_wer': 4.9, 'legacy_same_run_wer': 4.9, 'limit': 5.4, 'new_wer': 1.34, 'pass': True}.

Cleanup text set (qwen2.5-0.5b-instruct-q4_k_m.gguf): v0.1.6 571 / 764 ms (cleanup WER 7.0 %), v0.1.7 threads 714 / 939 ms, v0.1.7 + gate 653 / 940 ms (LLM ran 8/12, cleanup WER 7.0 %); same output 12/12.

Cleanup text set (qwen2.5-1.5b-instruct-q4_k_m.gguf): v0.1.6 1196 / 2176 ms (cleanup WER 7.9 %), v0.1.7 threads 1491 / 1971 ms, v0.1.7 + gate 1479 / 1968 ms (LLM ran 8/12, cleanup WER 7.9 %); same output 12/12.

Mic (PulseAudio null source): press → capture started 1.9 / 15 → 0.0 / 2.2; press → first new audio 1549 / 2016 → 49 / 1249 (9/10 presses inside the linger).

LLM grid (cleanup text set, 12 inputs; first six lines Qwen 2.5 1.5B, last six 0.5B; "lookahead" = prompt-lookup draft length, 0 = off):
```
llm threads 4 lookahead 0: p50 1138 p95 1485 ms, decode steps 210, drafted 0, accepted 0, same as first 12/12
llm threads 4 lookahead 4: p50 1084 p95 1392 ms, decode steps 62, drafted 208, accepted 124, same as first 12/12
llm threads 4 lookahead 10: p50 1427 p95 1839 ms, decode steps 48, drafted 362, accepted 138, same as first 12/12
llm threads 2 lookahead 0: p50 1462 p95 1946 ms, decode steps 210, drafted 0, accepted 0, same as first 12/12
llm threads 2 lookahead 4: p50 1245 p95 1594 ms, decode steps 62, drafted 208, accepted 124, same as first 12/12
llm threads 2 lookahead 10: p50 1604 p95 2066 ms, decode steps 48, drafted 362, accepted 138, same as first 12/12
llm threads 4 lookahead 0: p50 543 p95 740 ms, decode steps 198, drafted 0, accepted 0, same as first 12/12
llm threads 4 lookahead 4: p50 600 p95 782 ms, decode steps 58, drafted 192, accepted 116, same as first 12/12
llm threads 4 lookahead 10: p50 758 p95 942 ms, decode steps 45, drafted 335, accepted 129, same as first 12/12
llm threads 2 lookahead 0: p50 708 p95 926 ms, decode steps 198, drafted 0, accepted 0, same as first 12/12
llm threads 2 lookahead 4: p50 710 p95 917 ms, decode steps 58, drafted 192, accepted 116, same as first 12/12
llm threads 2 lookahead 10: p50 863 p95 1074 ms, decode steps 45, drafted 335, accepted 129, same as first 12/12
```


### Reading the numbers

- The big win is Tachys: when you pause before letting go, the text is already done (about 20-40 ms P50 on both runners, versus 3-5 s for v0.1.6). Without a pause v0.1.7 still lands in about 1 s because the LLM gate skips cleanup on text that doesn't need it and STT and speaker ID run side by side.
- The WER drop (4.9 -> 1.3 % Linux, 5.5 -> 1.5 % Windows) is mostly the gate: LibriSpeech references are verbatim, and v0.1.6 ran the LLM on every clip, which rewords. It is not evidence the app transcribes messy real speech better.
- When the LLM does run, that stage is slower in v0.1.7 (2 threads instead of 4 so it can share the CPU): about 1.2 -> 1.5 s P50 for the 1.5B model on the cleanup set. With the LLM forced on (HALO_ALWAYS_LLM=1) a paused take is still about 0.3-1 s faster with Tachys than without, and 0.7 s (Windows) to 3 s (Linux) faster than v0.1.6, but only 6 takes were run, so treat those as rough.
- Prompt-lookup decoding is off. In the grid a draft length of 4 is a little faster for the 1.5B model and slower for 0.5B; longer drafts are slower everywhere. Worth another look on real hardware.

### Not measured

- Real hardware of any kind, and GPUs (Halo is CPU-only in v0.1.x).
- Windows microphone numbers: the mic probe segfaults inside cpal when the Windows runner has no audio device (same in v0.1.6), so the Windows table has no mic row. Linux mic numbers come from a PulseAudio null source (silence), so they time device start-up and the linger, not a real mic.
- Insert time: typing / pasting the text into the target app (Docs, search boxes, Notepad) is not timed. "Release -> text" ends when the text is ready to insert.
- Real dictation speech (accents, noise, filler words, long takes), how often real users pause long enough for Tachys to hit, and speaker-ID accuracy.
