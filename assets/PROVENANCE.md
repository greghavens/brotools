# Bro Tools artwork

All artwork was created from scratch for Bro Tools. Nothing was copied, traced or adapted from another product. No third-party artwork, fonts or downloads were used. Only the logo came from an image-generation model.

- Each file in `icons/` uses hand-authored paths and geometric primitives on a 24-unit grid. A local Python script assembled the SVG markup, reusing geometry for related controls and reflecting paired actions.
- Each matching file in `png/` uses the alpha channel from a 384-pixel librsvg 2.63.5 render of the SVG. Pillow 12.3.0 reduced coverage to 64 pixels with Lanczos filtering and applied it to solid white RGB.
- `contact.png` uses the same source renders reduced to 48 and 16 pixels on #15191f. Read left to right in brief order. The sheet was reviewed and rendered again after revisions to small symbols including solo, migration and the control surface.
- The logo in `brand/` was generated for Bro Tools with an image-generation model from the project's own earlier wave-and-fader drawing. The area outside the tile was made transparent, and the smaller PNG sizes and the ICO were reduced from the 1024-pixel image with Lanczos filtering.
- The splash and all headers were generated locally with NumPy and Pillow. Original parametric curves, rings and discrete bars were drawn at enlarged scale, reduced with Lanczos filtering and composited with blurred highlights over shaded backgrounds with seeded grain. The splash combines two wave ribbons with a bank of level bars and reserves the left side for interface text.
- Dynamics uses a compression curve, EQ uses overlapping peaks and dips, reverb uses expanding rings and delay uses decaying pulse groups. Modulation varies phase, harmonic layers Lissajous curves and pitch uses rising sweeps. Utility uses a radial scale, instruments uses inclined bars, spatial uses rotating ellipses and restoration transitions from noise to a smooth signal.

The manifest lists all artwork and this document. Document dimensions are null. ICO dimensions describe the largest frame. The manifest excludes itself because writing its own digest would change the file.

The toolbar symbols in `toolbar/` are original artwork drawn for Bro Tools.
