# PNG search on rendered cards

**P = 1% met the real-card and fixture goals. PNG Suite missed the public time limit.** On complete writes, the two card sets and every public collection were smaller than master. Both real sets were faster in total and at the median and p90 on native and WASM. Raising P to 2% increased the JPEG collection by 1,904 bytes and Kodak by 28,228. At 3%, the project cards grew too. No tested P solved the overhead of pricing five streams on tiny images.

The search threshold is the minimum percentage of sampled bytes a slower search must save. The writer compares actual compressed streams. It tries Sparse, Greedy, Narrow and Full in order of measured throughput.

## Measurement

The baseline is master `b8c26bb06`. All runs used one Linux thread per process, Rust 1.101 and SIMD on wasm32. The input sets contain 187 community cards, 18 project cards and 553 fixture streams. The project set includes 13 PNGs and five WebPs. All 205 cards decoded. Card numbers are one-based within each set, in sorted path order.

The first tables measure compression from prepared pixels. Both writers used the same channel layout. Of the 205 cards, 131 used RGB and 74 used palette indices. The test recovered those inputs from master's own PNGs. It excluded decoding and palette construction from the timer, included sampling and compression, and counted the complete output bytes for cards. Fixture sizes include their original palette overhead. Each distinct filter and search combination was timed three times per image, rotating the threshold order and reusing the median for identical choices. The median averages the middle two values for even sets. The p90 is the file at rank ⌈0.9 × count⌉ after sorting by elapsed time.

### community (187)

| P (%) | Bytes | Native ms, sum / median / p90 | WASM ms, sum / median / p90 |
| --- | ---: | ---: | ---: |
| master | 15324766 | 1526.45 / 6.55 / 13.91 | 2000.49 / 8.71 / 19.53 |
| 0 | 15135718 | 1526.14 / 4.31 / 15.51 | 1892.13 / 5.55 / 19.94 |
| 1 | 15144438 | 1500.93 / 4.31 / 15.51 | 1868.37 / 5.48 / 19.94 |
| 2 | 15188930 | 1436.68 / 4.18 / 15.20 | 1795.38 / 5.12 / 19.41 |
| 3 | 15274359 | 1359.64 / 3.65 / 14.88 | 1709.71 / 4.93 / 17.79 |
| 4 | 15379666 | 1295.42 / 3.31 / 14.88 | 1635.97 / 4.71 / 17.79 |
| 6 | 15660718 | 1093.07 / 2.52 / 13.47 | 1402.16 / 3.92 / 17.64 |
| 8 | 15870122 | 989.49 / 2.38 / 13.07 | 1285.63 / 3.80 / 17.42 |
| 12 | 16314197 | 837.78 / 2.26 / 10.40 | 1123.91 / 3.70 / 12.49 |

### takumi (18)

| P (%) | Bytes | Native ms, sum / median / p90 | WASM ms, sum / median / p90 |
| --- | ---: | ---: | ---: |
| master | 1409662 | 154.09 / 8.31 / 15.05 | 189.58 / 10.21 / 16.80 |
| 0 | 1386448 | 123.91 / 5.86 / 14.29 | 145.89 / 6.59 / 16.72 |
| 1 | 1387252 | 120.10 / 5.52 / 14.29 | 141.74 / 6.40 / 16.72 |
| 2 | 1401630 | 109.39 / 3.77 / 13.67 | 130.32 / 4.66 / 15.43 |
| 3 | 1418932 | 94.73 / 3.73 / 10.53 | 114.48 / 4.60 / 12.92 |
| 4 | 1424578 | 92.60 / 3.61 / 10.53 | 112.42 / 4.60 / 12.92 |
| 6 | 1454034 | 78.88 / 3.36 / 9.26 | 97.60 / 4.28 / 11.45 |
| 8 | 1454637 | 77.64 / 3.36 / 9.26 | 96.21 / 4.28 / 11.45 |
| 12 | 1460726 | 69.25 / 3.36 / 6.75 | 86.77 / 4.28 / 9.01 |

### fixtures (553)

| P (%) | Bytes | Native ms, sum / median / p90 | WASM ms, sum / median / p90 |
| --- | ---: | ---: | ---: |
| master | 11744588 | 1447.37 / 1.73 / 6.00 | 2006.02 / 2.40 / 8.08 |
| 0 | 10914932 | 1064.39 / 1.01 / 4.58 | 1669.52 / 1.62 / 7.14 |
| 1 | 10935200 | 1007.59 / 0.86 / 4.16 | 1615.16 / 1.51 / 6.84 |
| 2 | 10986405 | 917.37 / 0.81 / 3.60 | 1513.42 / 1.40 / 6.44 |
| 3 | 11032999 | 875.67 / 0.78 / 3.56 | 1470.58 / 1.36 / 6.30 |
| 4 | 11057326 | 852.24 / 0.77 / 3.22 | 1442.27 / 1.36 / 6.15 |
| 6 | 11110934 | 827.35 / 0.77 / 2.93 | 1414.80 / 1.34 / 6.00 |
| 8 | 11136813 | 803.96 / 0.77 / 2.85 | 1390.47 / 1.33 / 5.70 |
| 12 | 11392030 | 759.54 / 0.77 / 2.81 | 1333.72 / 1.32 / 5.56 |

The prepared-input sweep and the complete writes below have different timing boundaries. In the sweep the community p90 at 1% was slower on both platforms. The complete writes include palette detection and used paired runs. The selected sizes agree exactly with the production writer on all 205 cards. The initial sweep that treated all opaque inputs as RGBA on master was discarded.

## Complete writes and renders

Card times are total / median / p90 in milliseconds.

The next tables time the production writer including palette construction and PNG framing. Each batch ran in master, candidate, candidate, master order on the same core per platform. The card runs discarded the first of four writes in each pass and used the median of the remaining six observations per file. The five largest increases in each metric use absolute differences. A dash means fewer than five files regressed.

The ten templates use the repository's seven registry preview examples and three playground examples. The renderer loaded Geist, Twemoji and the local SVG assets before timing. Each measurement starts with a node tree and ends with a complete PNG in memory. The first number is the full render time in milliseconds. The second is the time inside `write_image`. Each cell reports the median of 18 warm runs, excluding the first call in each pass. Totals sum the per-template medians. The gradient poster is 1080 × 1080. The other nine are 1200 × 630.

The total time includes rendering and encoding. The gradient poster took longer on both platforms. Its PNG encoding alone increased by 11.14 ms native and 13.50 ms in WASM. Independent decoding matched every pixel on the 205 cards and ten templates on both platforms.

### Node tree to PNG

| Template | Native master | Native P = 1 | WASM master | WASM P = 1 |
| --- | ---: | ---: | ---: | ---: |
| docs | 13.75 / 9.42 | 13.91 / 9.42 | 24.12 / 14.63 | 25.96 / 15.06 |
| blog-post | 21.28 / 18.42 | 15.32 / 12.42 | 34.54 / 26.55 | 25.04 / 16.48 |
| product-card | 10.29 / 7.43 | 6.22 / 3.40 | 16.54 / 10.25 | 18.04 / 7.63 |
| event | 8.00 / 6.81 | 5.39 / 4.03 | 15.87 / 10.28 | 13.97 / 7.57 |
| quote | 8.47 / 7.36 | 4.28 / 2.84 | 14.63 / 10.53 | 11.21 / 4.52 |
| repository | 7.39 / 6.44 | 4.83 / 3.55 | 12.03 / 9.14 | 7.39 / 5.56 |
| changelog | 7.34 / 6.36 | 4.56 / 3.37 | 14.00 / 9.33 | 8.26 / 5.55 |
| welcome | 7.01 / 6.11 | 2.74 / 1.93 | 10.19 / 8.54 | 11.77 / 7.27 |
| gradient-poster | 26.79 / 15.12 | 39.62 / 26.26 | 40.69 / 20.25 | 53.84 / 33.75 |
| theme-tokens | 7.21 / 6.29 | 2.51 / 1.75 | 10.74 / 8.97 | 6.57 / 4.63 |
| Total | 117.53 / 89.76 | 99.38 / 68.96 | 193.35 / 128.47 | 182.07 / 108.03 |

### community (187)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 15324766 | 15144438 | 99 |
| Native ms | 2109.13 / 6.87 / 23.33 | 1552.49 / 4.72 / 15.27 | 40 |
| WASM ms | 2958.71 / 9.25 / 34.91 | 2024.04 / 6.03 / 21.34 | 29 |

| Absolute increase | 1 | 2 | 3 | 4 | 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bytes | #097 (+84738) | #082 (+23032) | #024 (+16608) | #047 (+11682) | #130 (+11318) |
| Native ms | #097 (+14.442) | #022 (+8.920) | #021 (+8.251) | #136 (+6.898) | #083 (+5.973) |
| WASM ms | #097 (+15.026) | #022 (+8.970) | #021 (+8.672) | #136 (+6.578) | #047 (+5.393) |

### takumi (18)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 1409662 | 1387252 | 8 |
| Native ms | 196.74 / 9.89 / 21.81 | 122.48 / 5.47 / 14.71 | 2 |
| WASM ms | 276.77 / 13.47 / 32.73 | 163.06 / 7.63 / 17.82 | 2 |

| Absolute increase | 1 | 2 | 3 | 4 | 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bytes | #002 (+11756) | #012 (+10152) | #001 (+4487) | #017 (+1043) | #018 (+816) |
| Native ms | #012 (+3.557) | #014 (+2.458) | — | — | — |
| WASM ms | #012 (+4.105) | #014 (+2.954) | — | — | — |

## Public collections

These tables count one full write per decodable input. The machine was shared, and the two versions ran at different times. Small differences are sensitive to that load. PNG Suite took 4.38 ms more natively and 17.59 ms more in WASM. Times below are total / median / p90 in milliseconds.

### pngsuite (162)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 154306 | 83336 | 48 |
| Native ms | 12.98 / 0.03 / 0.07 | 17.36 / 0.08 / 0.23 | 159 |
| WASM ms | 30.04 / 0.05 / 0.12 | 47.63 / 0.11 / 0.33 | 154 |

### webp (133)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 63743313 | 63471204 | 61 |
| Native ms | 4090.16 / 2.65 / 10.89 | 2759.78 / 1.28 / 8.86 | 67 |
| WASM ms | 3946.20 / 3.16 / 14.07 | 3973.97 / 1.76 / 11.35 | 78 |

### jpeg (5)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 216111 | 215930 | 2 |
| Native ms | 22.48 / 5.03 / 7.75 | 11.36 / 1.32 / 3.97 | 1 |
| WASM ms | 37.09 / 7.78 / 18.02 | 15.64 / 1.96 / 5.41 | 1 |

### kodak (24)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 16010748 | 15963570 | 4 |
| Native ms | 1276.35 / 53.76 / 59.31 | 683.31 / 31.00 / 40.06 | 0 |
| WASM ms | 1227.29 / 49.50 / 57.24 | 897.45 / 39.87 / 49.15 | 3 |

### qoi (2846)

| Metric | master | P = 1 | Larger or slower |
| --- | ---: | ---: | ---: |
| Bytes | 1086092925 | 1038271077 | 876 |
| Native ms | 96938.64 / 5.72 / 90.41 | 49093.11 / 2.85 / 46.93 | 1105 |
| WASM ms | 96676.05 / 5.01 / 90.13 | 61492.07 / 3.77 / 59.56 | 1396 |

### Paired public check

The public totals above used a single write per image. To check for changes in machine load, I reran the four smaller collections in master, candidate, candidate, master order, using the same core for both writers on each platform. Each process wrote each image twice. The table sums the median of the four writes per file. The QOI collection was excluded from this repeat.

| Collection | master native ms | P = 1 native ms | Change | master WASM ms | P = 1 WASM ms | Change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| pngsuite | 5.74 | 15.07 | 162.48% | 18.17 | 29.36 | 61.59% |
| webp | 2709.82 | 2692.53 | -0.64% | 3597.70 | 3510.79 | -2.42% |
| jpeg | 16.62 | 10.63 | -36.03% | 23.42 | 13.61 | -41.90% |
| kodak | 770.34 | 626.99 | -18.61% | 1033.85 | 778.09 | -24.74% |

## Skipping repeated pixels

Neither trial met the stop rule. Both increased card bytes, neither reached 1.5× the branch speed on real cards, and both slowed Kodak by more than 3%. The product keeps the P = 1 writer without either experiment.

The baseline already checks offsets of one byte, one pixel and one row before walking its hash chains. A separate native profile of the branch counted the bytes that already used 258-byte copies at those offsets. They covered 61.1% of the community streams, 54.0% of the project streams, 82.2% of fixtures and 0.28% of Kodak. On community cards, sampling took 110 ms and encoding took 1,329 ms in that pass. Removing the sampler alone could not reach the target.

DEFLATE copies filtered bytes. Equal source pixels can produce different residuals, especially where the filter changes. Both trials checked the filtered stream and respected the start of each independent segment and the DEFLATE window. An identical 1200-pixel RGB row still needs at least 14 length tokens because the longest copy spans 258 bytes.

- Trial A packed equality at pixel and row distances into two masks per 64 bytes. It counted leading matches with `trailing_ones` and copied runs of at least eight bytes without inserting them. In sampling, the fraction of pixels differing from both neighbours scaled the 1% search threshold. This trial paid to build masks even on bytes the previous writer skipped.
- Trial B kept the original sampler. It compared eight lanes of eight bytes on demand after the first eight bytes matched. It bypassed search and insertion only for runs of 64 bytes or longer. Community native time fell 1.5%, but WASM time grew 23.2%. The change also added 0.58% to community bytes.

These runs timed compression from the prepared inputs. Each trial ran alongside master and the committed writer in a single executable per platform. Order rotated per image and repetition. Each image contributed the median of three timings. Both trials matched the source pixels or palette indices on all 782 inputs after independent decompression and PNG unfiltering. Native and WASM sizes agreed. Times from this harness exclude the complete writer’s palette detection and framing.

### Trial A

| Set | Platform | Writer | Bytes | Total ms | Median ms | p90 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| community | native | master | 15324766 | 1471.029 | 6.130 | 12.191 |
| community | native | P = 1 | 15144438 | 1494.162 | 4.183 | 15.267 |
| community | native | Trial A | 15442805 | 1803.931 | 5.774 | 23.261 |
| community | wasm | master | 15324766 | 1953.496 | 8.578 | 18.203 |
| community | wasm | P = 1 | 15144438 | 1902.065 | 5.573 | 19.799 |
| community | wasm | Trial A | 15442805 | 2603.321 | 9.328 | 30.751 |
| takumi | native | master | 1409662 | 151.962 | 8.292 | 14.298 |
| takumi | native | P = 1 | 1387252 | 120.581 | 5.479 | 14.372 |
| takumi | native | Trial A | 1405169 | 158.027 | 7.220 | 17.039 |
| takumi | wasm | master | 1409662 | 188.541 | 10.162 | 16.888 |
| takumi | wasm | P = 1 | 1387252 | 146.292 | 6.449 | 17.461 |
| takumi | wasm | Trial A | 1405169 | 219.696 | 10.362 | 22.198 |
| fixtures | native | master | 11744588 | 1577.147 | 1.976 | 6.369 |
| fixtures | native | P = 1 | 10935200 | 1079.704 | 0.969 | 4.593 |
| fixtures | native | Trial A | 11028685 | 1734.288 | 1.778 | 6.710 |
| fixtures | wasm | master | 11744588 | 2054.839 | 2.589 | 8.388 |
| fixtures | wasm | P = 1 | 10935200 | 1690.593 | 1.577 | 6.957 |
| fixtures | wasm | Trial A | 11028685 | 2876.951 | 3.096 | 11.950 |
| kodak | native | master | 16010748 | 484.194 | 19.719 | 23.609 |
| kodak | native | P = 1 | 15963570 | 652.697 | 29.804 | 37.195 |
| kodak | native | Trial A | 15937275 | 771.637 | 33.286 | 41.458 |
| kodak | wasm | master | 16010748 | 592.496 | 24.475 | 28.166 |
| kodak | wasm | P = 1 | 15963570 | 774.737 | 34.744 | 42.633 |
| kodak | wasm | Trial A | 15937275 | 943.594 | 40.510 | 51.587 |

### Trial B

| Set | Platform | Writer | Bytes | Total ms | Median ms | p90 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| community | native | master | 15324766 | 1411.495 | 5.858 | 12.264 |
| community | native | P = 1 | 15144438 | 1449.085 | 4.181 | 16.491 |
| community | native | Trial B | 15232807 | 1427.942 | 4.052 | 14.853 |
| community | wasm | master | 15324766 | 1838.846 | 7.995 | 16.391 |
| community | wasm | P = 1 | 15144438 | 1777.297 | 5.249 | 18.609 |
| community | wasm | Trial B | 15232807 | 2189.243 | 7.494 | 22.464 |
| takumi | native | master | 1409662 | 149.876 | 8.122 | 13.520 |
| takumi | native | P = 1 | 1387252 | 118.065 | 5.535 | 14.221 |
| takumi | native | Trial B | 1392659 | 118.033 | 4.771 | 14.333 |
| takumi | wasm | master | 1409662 | 196.922 | 9.996 | 18.720 |
| takumi | wasm | P = 1 | 1387252 | 146.867 | 6.265 | 16.531 |
| takumi | wasm | Trial B | 1392659 | 192.929 | 8.878 | 19.851 |
| fixtures | native | master | 11744588 | 1510.928 | 1.868 | 6.122 |
| fixtures | native | P = 1 | 10935200 | 1039.053 | 0.945 | 4.275 |
| fixtures | native | Trial B | 10955191 | 1038.240 | 0.949 | 4.278 |
| fixtures | wasm | master | 11744588 | 2169.552 | 2.656 | 8.956 |
| fixtures | wasm | P = 1 | 10935200 | 1733.502 | 1.636 | 7.196 |
| fixtures | wasm | Trial B | 10955191 | 2433.283 | 2.619 | 9.890 |
| kodak | native | master | 16010748 | 476.767 | 19.530 | 23.150 |
| kodak | native | P = 1 | 15963570 | 624.278 | 28.715 | 35.326 |
| kodak | native | Trial B | 15963349 | 700.088 | 31.381 | 39.887 |
| kodak | wasm | master | 16010748 | 601.292 | 24.625 | 28.852 |
| kodak | wasm | P = 1 | 15963570 | 777.569 | 35.135 | 43.948 |
| kodak | wasm | Trial B | 15963349 | 864.946 | 38.837 | 48.988 |
