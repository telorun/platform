import { AppWindow, Globe, Library, Unlink } from "lucide-react";
import { labelOf } from "../../architecture/labels";
import {
  isDescribed,
  moduleFile,
  type WorkspaceBox,
  type WorkspaceLink,
} from "../../architecture/workspace-map";
import { LinkCanvas, type CanvasBox } from "./LinkCanvas";

const ROLES = {
  application: { icon: AppWindow, words: "Application" },
  library: { icon: Library, words: "Shared library" },
  external: { icon: Globe, words: "Outside system" },
  absent: { icon: Unlink, words: "No module" },
} as const;

/** Every application, shared library and outside system of the workspace, with
 *  what they use and react to. Computed, so it has no file and no source. */
export function WorkspaceMap({
  graph,
  onOpen,
}: {
  graph: { boxes: readonly WorkspaceBox[]; links: readonly WorkspaceLink[] };
  /** Given the workspace-relative path of a module's file. */
  onOpen: (path: string) => void;
}) {
  const boxes: CanvasBox[] = graph.boxes.map((box) => {
    const { module } = box;
    return {
      id: box.id,
      name: box.role === "external" || !module ? labelOf(box.name) : box.name,
      icon: ROLES[box.role].icon,
      lines: [{ text: ROLES[box.role].words }],
      solid: !!module,
      badges:
        box.role === "absent" ? [["Missing", 1]] : module && !isDescribed(module) ? [["Not described", 1]] : [],
      onOpen: module ? () => onOpen(moduleFile(module)) : undefined,
    };
  });
  return (
    <div className="h-full min-h-0 w-full min-w-0 flex-1">
      <LinkCanvas boxes={boxes} links={graph.links} label="Map of the workspace" />
    </div>
  );
}
