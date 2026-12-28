# Design

RustySteel and [Leopard Bar](https://github.com/finnwasabi/leopard-bar) are made by one person and share one design:

- **Black and white for everything that stands still.** Colour is kept for data: here, for the channels.
- **One tile.** A black square of 240 on a grid of 256, corners of 54, a hairline of white at 16%. Inside it only white, cut by black lines of one width.
- **The notch.** A white cap with a dark slot: on the sliders of both windows, in the G of RustySteel, in the forehead of the leopard.
- **One typeface,** Archivo: expanded for the name, slightly expanded for headings, normal for text.
- **Pictures** are monochrome, on pure black, lit from the edge, and show a machined object. Here it is the cap of a fader.

The colours of the window are at the top of [`style.css`](../apps/rustysteel-ui/web/style.css), as steps of OKLCH for the light and the dark theme.

`python design/brand.py` draws `docs/images/banner.jpg` and `social-preview.jpg`. It needs Pillow and Microsoft Edge. The social preview is then set by hand in the settings of the repository.

## The picture

`art/fader.jpg` was made with Qwen-Image 2512 (Apache-2.0, 4 step version) on a PC at home, seed 700. The mark, the name and the layout are drawn in code. Prompt:

> Close-up of one single mixing console fader cap machined from brushed steel, a rounded rectangular block with one deep horizontal groove across its middle, seated on a straight vertical black slot in a matte black faceplate, three quarter view, centered, Octane render, hard surface 3D industrial design, matte black ceramic and brushed steel, crisp panel gaps, black and white, monochrome, pure black background, thin white rim light from the upper right, premium product photography, minimal, no text, no letters
