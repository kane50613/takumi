import { PROJECT_LINK_REL, type Project } from "~/data/showcase";

/** Share images from other projects, edge to edge. */
export function Wall({ projects }: { projects: Project[] }) {
  return (
    <ul className="grid grid-cols-2 lg:grid-cols-4">
      {projects.map(({ title, url, image, width, height }) => {
        const name = title ?? new URL(url).hostname.replace(/^www\./, "");

        return (
          <li key={url}>
            <a
              href={url}
              target="_blank"
              rel={PROJECT_LINK_REL}
              className="group relative block overflow-hidden outline-none"
            >
              <img
                src={image}
                alt={name}
                width={width}
                height={height}
                loading="lazy"
                decoding="async"
                className="aspect-40/21 h-auto w-full bg-card object-cover"
              />
              <span
                aria-hidden
                className="absolute inset-0 flex items-end bg-[#ff3d14] p-4 text-lg font-semibold text-black opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-visible:opacity-100"
              >
                {name}
              </span>
            </a>
          </li>
        );
      })}
    </ul>
  );
}
