import { Mark } from "../../../docs/app/components/mark";

export const name = "og-image";

export const width = 1200;
export const height = 630;

export const fonts = ["geist/Geist[wght].woff2"];

export default function OgImage() {
  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        padding: 28,
        backgroundColor: "#ffc2a6",
        color: "#121212",
        fontFamily: "Geist",
      }}
    >
      <div style={{ height: "60%", flexShrink: 0, overflow: "hidden", borderRadius: 72 }}>
        <Mark columns={6} />
      </div>
      <div
        style={{
          display: "flex",
          flex: 1,
          alignItems: "center",
          padding: "20px 20px 0",
          fontSize: 100,
          fontWeight: 600,
          lineHeight: 1,
          letterSpacing: "-0.045em",
        }}
      >
        <div>
          JSX and CSS to images
          <br />
          and PDFs. No browser.
        </div>
      </div>
    </div>
  );
}
