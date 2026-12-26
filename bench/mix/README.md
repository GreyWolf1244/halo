# Speaker mixtures (v0.2.0 "Focus on my voice")

LibriSpeech test-clean (CC BY 4.0), 95 clips. 8 target speakers (4 F / 4 M),
each with 4 enrollment utterances (`enroll.tsv`, averaged into a profile the
way onboarding does) and 4 test utterances; interferers are utterances of 8
other test-clean speakers. None of these utterances is in `bench/librispeech`.

`takes.tsv`: id, kind, recipe (JSON), target transcript, other speaker's
transcript. halo-bench rebuilds the audio from the recipe (no mixed audio is
stored):
- `clean`: the target utterance alone.
- `interleaved`: someone else talks in a gap before, between or after the
  target's speech (0.5 s gaps, equal loudness).
- `overlap-5/+0/+5`: another speaker starts 30 % into the target utterance and
  talks over it, at -5 / 0 / +5 dB target-to-interferer ratio.
- `short-*`: a short 1-2 word bit of the target's speech (0.3-0.75 s, like
  "yes" or "okay"): alone, after the target's sentence, after a bystander, and
  6 dB quieter before the sentence (false-drop check).

Recipe parts: `[clip, gap_s, gain_db (, start_s, end_s)]`, each part scaled so
its whole clip has the first clip's RMS times its gain.
Built by the generator scripts kept with the project notes (spk_data.py,
spk_short.py; random seed 7).
