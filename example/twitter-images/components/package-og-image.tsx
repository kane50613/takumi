import { Box, Code, Heart, List, Package, Puzzle, Scale, Star, Type, Variable } from "lucide-react";
import { SiGithub } from "@icons-pack/react-simple-icons";

export const name = "package-og-image";

export const width = 1200;
export const height = 630;

export const fonts = ["geist/Geist[wght].woff2", "geist/GeistMono[wght].woff2"];

export const images = [{ src: "logo.svg", path: "takumi.svg" }];
const compactFormat = new Intl.NumberFormat("en", {
  notation: "compact",
  maximumFractionDigits: 1,
});

const symbols = [
  { Icon: Code, title: "Functions", names: ["render", "loadFont"] },
  { Icon: Box, title: "Classes", names: ["Renderer"] },
  { Icon: Puzzle, title: "Interfaces", names: ["RenderOptions"] },
  { Icon: Type, title: "Type Aliases", names: ["CSSProperties"] },
  { Icon: Variable, title: "Variables", names: ["defaultConfig"] },
  { Icon: List, title: "Enums", names: ["RenderMode"] },
  { Icon: Package, title: "Namespaces", names: ["Takumi"] },
];

export default function PackageOgImageExample() {
  return (
    <div
      style={{
        position: "relative",
        overflow: "hidden",
        width: "100%",
        height: "100%",
        backgroundColor: "#020617",
        color: "#e2e8f0",
        fontFamily: "Geist",
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
      }}
    >
      <div
        style={{
          position: "absolute",
          top: -40,
          left: 48,
          width: 700,
          height: 700,
          borderRadius: "50%",
          filter: "blur(64px)",
          backgroundColor: "rgba(226, 232, 240, 0.03)",
        }}
      />

      <div
        style={{
          padding: "3.75rem",
          display: "flex",
          flexDirection: "column",
          gap: "3rem",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: "1rem" }}>
          <img src="logo.svg" width={60} height={60} alt="logo" />
          <h1
            style={{
              fontSize: "2.75rem",
              margin: 0,
              letterSpacing: "-0.04em",
              fontFamily: "Geist Mono",
            }}
          >
            takumi.kane.tw
          </h1>
        </div>

        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "0.75rem",
            maxWidth: "100%",
          }}
        >
          <div
            style={{
              fontSize: "4.75rem",
              letterSpacing: "-0.05em",
              lineHeight: 1,
              lineClamp: 1,
              wordBreak: "break-all",
              textOverflow: "ellipsis",
              overflow: "hidden",
              fontFamily: "Geist Mono",
            }}
          >
            takumi-js/helpers
          </div>
          <div
            style={{
              fontSize: "2.25rem",
              opacity: 0.7,
              paddingTop: "0.75rem",
              lineHeight: 1,
              fontFamily: "Geist Mono",
            }}
          >
            v0.7.0
          </div>
        </div>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: "1.25rem",
            fontSize: "2rem",
            color: "rgba(226, 232, 240, 0.7)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "0.5rem" }}>
            <SiGithub width={28} height={28} fill="white" />
            <span>
              kane50613
              <span style={{ opacity: 0.5 }}>/</span>
              takumi
            </span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: "0.5rem" }}>
            <Star width={28} height={28} fill="white" />
            <span>{compactFormat.format(3020)}</span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: "0.5rem" }}>
            <Heart width={28} height={28} fill="white" />
            <span>{compactFormat.format(841)}</span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: "0.5rem" }}>
            <Scale width={28} height={28} />
            <span>MIT</span>
          </div>
        </div>
      </div>
      <div
        style={{
          position: "absolute",
          right: "2rem",
          top: "2rem",
          bottom: "2rem",
          width: 340,
          display: "flex",
          flexDirection: "column",
          gap: 2,
          opacity: 0.3,
          overflow: "hidden",
          fontSize: "1.25rem",
          lineHeight: 1.45,
          color: "rgba(226, 232, 240, 0.95)",
          fontFamily: "Geist Mono",
        }}
      >
        {symbols.flatMap(({ Icon, title, names }) =>
          [title, ...names].map((label, index) => (
            <div
              key={label}
              style={{
                display: "flex",
                alignItems: "center",
                paddingLeft: index > 0 ? "20px" : 0,
              }}
            >
              <Icon width={18} height={18} />
              <span
                style={{
                  marginLeft: "0.5rem",
                  fontSize: index === 0 ? "1.05rem" : "1.2rem",
                }}
              >
                {label}
              </span>
            </div>
          )),
        )}
      </div>
    </div>
  );
}
