# usagi-io

Turns objects' native data into common file formats, as
`docs/ASSET_PIPELINE.md` designs: adapters turn `usagi-pkg`'s types into a
few game-independent asset models (`Audio`, `Image`); a `Writer` writes a
model to one format and refuses an asset it can't hold without loss; a
`Reader` reads one from a format. `usagi pkg export` uses it. Keep it free of
`usagi-cli`.

| Path | Contents |
|---|---|
| `src/lib.rs` | The `Writer` and `Reader` traits, `Refused`, `Unusable`. |
| `src/audio.rs` | `Audio` from a `Sound`; `WavWriter`. |
| `src/image.rs` | `Image` from a texture (`Image::from_texture_object`), DXT compression, thumbnails; PNG, TGA and DDS writers; TGA and DDS readers. |
| `src/texture.rs` | Making a texture from an `Image` and adding it to a package (`import_texture`). |
| `src/factory.rs` | UnrealEd's texture factory: `PcxReader`, `BmpReader`, and `texture_factory` (TGA read as the factory reads it). |
| `src/editor.rs` | What `TEXTURE IMPORT` does to an image (`editor_texture`: mipmaps, colours, compression, with the engine's arithmetic) and its tags (`editor_texture_tags`, and a font page's, `font_page_tags`). |
| `src/font.rs` | UnrealEd's TrueType font factory: finding font files (`FontLibrary`), the factory's properties (`TrueTypeOptions`), and drawing a font's characters and pages (`true_type_font`). |
| `src/dxt.rs` | DXT1/3/5 block encoding and decoding. |
| `src/preview.rs` | What an object looks like (`preview`), by class (`PREVIEWERS`, one row per class), for the language server's hover. |
