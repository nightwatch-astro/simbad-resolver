Fixed Bolero replay corpus for `tests/fuzz_parse.rs`. Pull-request runs replay
only these files. `basic_row_from_typed_fields`, `normalize_and_tokens` and
`wire_helpers_on_arbitrary_text` hold 64 pseudo-random byte files each
(`random.Random(0x5EED)`). `caldwell_lookup` holds one file per byte value
`0..=127`, which covers every Caldwell number once.
