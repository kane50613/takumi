export interface PipelineStageText {
  title: string;
  caption: string;
}

export const RENDER_PIPELINE_STAGES = [
  {
    title: "Input",
    caption:
      "A render starts from JSX, an HTML string, or a node tree of container, text, and image nodes.",
  },
  {
    title: "Lay out",
    caption:
      "Takumi applies the styles, then lays out every box with Flexbox, Grid, block, float, table, or inline layout.",
  },
  {
    title: "Output",
    caption: "The same layout becomes an image, a PDF, or a paint tree.",
  },
] as const;

export const PAINT_PIPELINE_STAGES = [
  {
    title: "Lay out",
    caption: "Layout places every box, paragraph, and image as a rectangle on the canvas.",
  },
  {
    title: "Paint tree",
    caption: "Each node lists what it draws, with every CSS value already resolved.",
  },
  {
    title: "Draw",
    caption: "Your renderer replays tree.steps in order, from the bottom up.",
  },
] as const;
