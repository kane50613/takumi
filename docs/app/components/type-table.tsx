import { cva } from "class-variance-authority";
import Link from "fumadocs-core/link";
import { asMarkdown } from "fumadocs-core/server";
import type { ReactNode } from "react";
import { cn } from "~/lib/utils";

interface ParameterNode {
  name: string;
  description: ReactNode;
}

export interface TypeNode {
  /**
   * Additional description of the field
   */
  description?: ReactNode;

  /**
   * type signature (short)
   */
  type: ReactNode;

  /**
   * type signature (full)
   */
  typeDescription?: ReactNode;

  /**
   * Optional `href` for the type
   */
  typeDescriptionLink?: string;

  default?: ReactNode;

  required?: boolean;
  deprecated?: boolean;

  parameters?: ParameterNode[];

  returns?: ReactNode;
}

const keyVariants = cva("text-fd-primary", {
  variants: {
    deprecated: {
      true: "line-through text-fd-primary/50",
    },
  },
});

function hasValue(value: ReactNode): boolean {
  return value !== undefined && value !== null && typeof value !== "boolean" && value !== "";
}

function renderMarkdownTable(type: Record<string, TypeNode>) {
  const entries = Object.entries(type);
  const showDefault = entries.some(([, item]) => hasValue(item.default));

  return (
    <table>
      <thead>
        <tr>
          <th>Prop</th>
          <th>Type</th>
          {showDefault && <th>Default</th>}
          <th>Description</th>
        </tr>
      </thead>
      <tbody>
        {entries.map(([name, item]) => {
          const prop = (
            <code>
              {name}
              {!item.required && "?"}
            </code>
          );
          const typeCell = <code>{item.type}</code>;

          return (
            <tr key={name}>
              <td>{item.deprecated ? <del>{prop}</del> : prop}</td>
              <td>
                {item.typeDescriptionLink ? (
                  <a href={item.typeDescriptionLink}>{typeCell}</a>
                ) : (
                  typeCell
                )}
              </td>
              {showDefault && (
                <td>{hasValue(item.default) ? <code>{item.default}</code> : null}</td>
              )}
              <td>{item.description}</td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

export function TypeTable({ type }: { type: Record<string, TypeNode> }) {
  if (asMarkdown()) {
    return renderMarkdownTable(type);
  }

  return (
    <div className="@container flex flex-col p-1 bg-fd-card text-fd-card-foreground rounded-2xl border my-6 text-sm overflow-hidden">
      <div className="flex font-medium items-center px-3 py-1 not-prose text-fd-muted-foreground">
        <p className="w-[25%]">Prop</p>
        <p className="w-[25%]">Type</p>
        <p className="@max-xl:hidden w-[50%]">Description</p>
      </div>
      {Object.entries(type).map(([key, value]) => (
        <Item key={key} name={key} item={value} />
      ))}
    </div>
  );
}

function Item({
  name,
  item: { required = false, deprecated, type, typeDescriptionLink, description },
}: {
  name: string;
  item: TypeNode;
}) {
  return (
    <div className="overflow-hidden rounded-xl relative flex flex-row items-center w-full group text-start px-3 py-2 not-prose hover:bg-fd-accent">
      <code
        className={cn(
          keyVariants({
            deprecated,
            className: "min-w-fit w-[25%] font-medium pe-2",
          }),
        )}
      >
        {name}
        {!required && "?"}
      </code>
      {typeDescriptionLink ? (
        <Link href={typeDescriptionLink} className="underline font-mono pe-2 w-[25%]">
          {type}
        </Link>
      ) : (
        <span className="font-mono pe-2 w-[25%]">{type}</span>
      )}
      <p className="@max-lg:hidden">{description}</p>
    </div>
  );
}
