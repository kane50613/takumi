import { Mark } from "../../../docs/app/components/mark";

export const name = "og-image";

export const width = 1200;
export const height = 630;

export const fonts = ["geist/Geist[wght].woff2"];

export const images = [{ src: "sticker.svg", path: "../../docs/public/sticker.svg" }];

export default function OgImage() {
  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        backgroundColor: "#ffc4da",
        color: "#121212",
        fontFamily: "Geist",
      }}
    >
      <div style={{ height: "60%" }}>
        <Mark columns={6} />
      </div>
      <div
        style={{
          display: "flex",
          flex: 1,
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 48px",
        }}
      >
        <div style={{ fontSize: 84, fontWeight: 600, lineHeight: 1, letterSpacing: "-0.045em" }}>
          JSX and CSS to images
          <br />
          and PDFs. No browser.
        </div>
        <img src="sticker.svg" alt="" style={{ height: 84 }} />
      </div>
    </div>
  );
}
