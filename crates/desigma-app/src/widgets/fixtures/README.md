# Test fonts

Used only by tests (`#[cfg(test)]`), to shape Hebrew and Arabic through egui with real fonts. The
app itself loads system fonts (`theme::install_cjk_fallback`), which tests skip.

| File | Source | Covers |
|---|---|---|
| `NotoSansHebrew-subset.ttf` | Noto Sans Hebrew 3.001, Fontsource `noto-sans-hebrew` `hebrew-400-normal.ttf` | space, U+0590-05FF |
| `NotoSansArabic-subset.ttf` | Noto Sans Arabic 2.012, Fontsource `noto-sans-arabic` v33 `arabic-400-normal.ttf` | space, U+0621-0652, U+0660-0669 |

Both are licensed under the SIL Open Font License 1.1 (`OFL.txt`), and were cut down with
fontTools, keeping their layout tables so Arabic letters still join:

```sh
python -m fontTools.subset hebrew-400-normal.ttf --unicodes="U+0020,U+0590-05FF" --layout-features='*' --output-file=NotoSansHebrew-subset.ttf
python -m fontTools.subset arabic-400-normal.ttf --unicodes="U+0020,U+0621-064A,U+064B-0652,U+0660-0669" --layout-features='*' --output-file=NotoSansArabic-subset.ttf
```
