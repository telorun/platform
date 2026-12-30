import type { ReactNode } from "react";
import { cn } from "@/lib/utils";
import { Button } from "../ui/button";

/** A button that says why it cannot be pressed, in a tooltip and to a screen
 *  reader. */
export function ActionButton({
  blocked,
  hint,
  className,
  children,
  ...props
}: Omit<React.ComponentProps<typeof Button>, "disabled"> & {
  /** Why it is disabled; null or absent when it is not. */
  blocked?: string | null;
  /** What it does, where its label does not say it all. */
  hint?: string;
  children: ReactNode;
}) {
  return (
    <span className="inline-flex" data-tooltip={blocked ?? hint}>
      <Button
        {...props}
        className={cn(blocked && "pointer-events-none", className)}
        disabled={!!blocked}
        aria-description={blocked ?? hint}
      >
        {children}
      </Button>
    </span>
  );
}
