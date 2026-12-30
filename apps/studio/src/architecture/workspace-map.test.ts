import { describe, expect, it } from "vitest";
import { example, exampleWorkspace } from "../test-support/architecture-examples";
import { architectureFileRole } from "./architecture-files";
import { readArchitecture, type ArchitectureRead } from "./read-architecture";
import { importedDirectories, usersOf, workspaceLinks, workspaceModules, type ManifestModule } from "./workspace-map";

const readsOf = (files: Record<string, string>): Map<string, ArchitectureRead> =>
  new Map(
    Object.entries(files)
      .filter(([path]) => architectureFileRole(path))
      .map(([path, text]) => [path, readArchitecture(text)]),
  );

const application = (directory: string, name: string, imports: string[] = []): ManifestModule => ({
  directory,
  name,
  type: "application",
  imports,
});

/** The list the authoring agent proves its own module rule against. */
const modulePaths = JSON.parse(example("module-paths.json")) as {
  files: string[];
  paths: { path: string; module: string | null }[];
}[];

describe("the modules of a workspace", () => {
  it.each(modulePaths)("are the ones the agent's paths belong to", ({ files, paths }) => {
    const manifests = files
      .filter((file) => file === "telo.yaml" || file.endsWith("/telo.yaml"))
      .map((file) => application(file.replace(/\/?telo\.yaml$/, ""), file));
    const modules = workspaceModules(manifests, readsOf(Object.fromEntries(files.map((file) => [file, ""]))));
    const expected = new Set(paths.flatMap(({ module }) => module ?? []));
    expect(modules.map((module) => module.directory)).toEqual([...expected].sort());
  });

  it("lists an application with a test suite once", () => {
    const manifests = [application("", "Shop"), application("tests", "ShopSuite")];
    expect(workspaceModules(manifests, new Map()).map((module) => module.name)).toEqual(["Shop"]);
  });

  it("joins the files of the example workspace", () => {
    const manifests = [application("apps/room-booking", "RoomBooking")];
    const modules = workspaceModules(manifests, readsOf(exampleWorkspace()));
    const graph = workspaceLinks(modules, manifests);
    const users = (name: string) => usersOf(modules.find((module) => module.name === name)!, graph);

    expect(users("Employees")).toEqual(["DeskBooking"]);
    expect(users("RoomBooking")).toEqual(["DeskBooking"]);
    expect(graph.links).toContainEqual({
      from: "module/apps/desk-booking",
      to: "module/apps/room-booking",
      uses: ["List own bookings"],
      reactsTo: [],
    });
    // Listed by Room booking and used by no operation.
    expect(graph.links).toContainEqual({
      from: "module/apps/room-booking",
      to: "external/companyLogin",
      uses: [],
      reactsTo: [],
      beside: true,
    });
  });

  it("draws a module with no file from its imports, its own libraries followed", () => {
    const directories = new Map([["/w/libs/money/telo.yaml", "libs/money"]]);
    const imports = importedDirectories(
      "/w/apps/shop/telo.yaml",
      new Map([
        ["/w/apps/shop/telo.yaml", new Set(["/w/apps/shop/orders.yaml"])],
        ["/w/apps/shop/orders.yaml", new Set(["/w/libs/money/telo.yaml", "/w/apps/shop/telo.yaml"])],
      ]),
      directories,
    );
    const manifests: ManifestModule[] = [
      application("apps/shop", "Shop", imports),
      { directory: "libs/money", name: "Money", type: "library", imports: [] },
    ];
    const graph = workspaceLinks(workspaceModules(manifests, new Map()), manifests);
    expect(graph.links).toEqual([{ from: "module/apps/shop", to: "module/libs/money", uses: [], reactsTo: [] }]);
  });
});
