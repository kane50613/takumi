---
packages:
  takumi-raster: patch
---

# Large and rect-shaped fills cover their pixels as in Chromium

Fills in raster output now cover the same pixels Chromium covers in a few more cases, and their edges can shade a level differently:

- An aliased fill larger than 16383 pixels covers its whole size instead of leaving the rest empty.
- An anti-aliased fill larger than 8191 pixels keeps its anti-aliasing.
- A rect drawn with extra points along its sides or without a closing segment fills as a rect.
- A curve that crosses the canvas edge shades the pixels along that edge as Chromium does.
- A canvas stroke drawn under a scale outlines its round caps and joins in as many segments as Chromium does, so they stay smooth.
- A border side clipped without anti-aliasing keeps a pixel its edge crosses exactly at the centre, where a clip on half pixels used to drop the whole clip.
