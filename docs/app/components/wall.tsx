import { PROJECT_LINK_REL, type Project } from "~/data/showcase";
import { cn } from "~/lib/utils";

/** A project's picture, with its name in the corner on hover. */
export function Tile({ project, className }: { project: Project; className?: string }) {
  return (
    <a
      href={project.url}
      target="_blank"
      rel={PROJECT_LINK_REL}
      className={cn("group block -outline-offset-2 focus-visible:outline-2", className)}
    >
      <img
        src={project.image}
        alt={project.title}
        width={960}
        height={504}
        loading="lazy"
        decoding="async"
        className="h-auto w-full bg-card"
      />
      <span
        aria-hidden
        className="absolute bottom-0 left-0 bg-background px-3 py-1.5 text-sm font-medium text-foreground opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-visible:opacity-100"
      >
        {project.title}
      </span>
    </a>
  );
}

/** Every project, edge to edge. As many of the first as leave no gap in the last row are drawn large. */
export function Wall({ projects }: { projects: Project[] }) {
  return (
    <ul className="grid grid-flow-dense grid-cols-2 lg:grid-cols-4">
      {projects.map((project, index) => (
        <li
          key={project.url}
          className={cn("relative", index < projects.length % 4 && "col-span-2 row-span-2")}
        >
          <Tile project={project} />
        </li>
      ))}
    </ul>
  );
}
