# Bro Tools artwork

All artwork was created from scratch for Bro Tools. Nothing was copied, traced or adapted from another product. No third-party artwork, fonts, downloads or image-generation models were used.

- Each file in `icons/` uses hand-authored paths and geometric primitives on a 24-unit grid. A local Python script assembled the SVG markup, reusing geometry for related controls and reflecting paired actions.
- Each matching file in `png/` uses the alpha channel from a 384-pixel librsvg 2.63.5 render of the SVG. Pillow 12.3.0 reduced coverage to 64 pixels with Lanczos filtering and applied it to solid white RGB.
- `contact.png` uses the same source renders reduced to 48 and 16 pixels on #15191f. Read left to right in brief order. The sheet was reviewed and rendered again after revisions to small symbols including solo, migration and the control surface.
- `brand/brotools.svg` is an original vector drawing of a wave and a fader on a rounded gradient tile. Its PNG sizes were downsampled independently from a 3072-pixel librsvg render with Pillow. The ICO packages the six PNGs from 16 through 256 pixels.
- The splash and all headers were generated locally with NumPy and Pillow. Original parametric curves, rings and discrete bars were drawn at enlarged scale, reduced with Lanczos filtering and composited with blurred highlights over shaded backgrounds with seeded grain. The splash combines two wave ribbons with a bank of level bars and reserves the left side for interface text.
- Dynamics uses a compression curve, EQ uses overlapping peaks and dips, reverb uses expanding rings and delay uses decaying pulse groups. Modulation varies phase, harmonic layers Lissajous curves and pitch uses rising sweeps. Utility uses a radial scale, instruments uses inclined bars, spatial uses rotating ellipses and restoration transitions from noise to a smooth signal.

The manifest lists all artwork and this document. Document dimensions are null. ICO dimensions describe the largest frame. The manifest excludes itself because writing its own digest would change the file.
