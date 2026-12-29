import { render } from "takumi-pdf";
import { PageNumber } from "takumi-pdf/primitives";
import { label } from "./label";

function Invoice() {
  return (
    <div>
      <div>Invoice</div>
      <div style={{ breakBefore: "page" }}>{label} $45</div>
    </div>
  );
}
await render(<Invoice />, {
  size: { width: 240, height: 120 },
  margin: 24,
  footer: <PageNumber />,
});
