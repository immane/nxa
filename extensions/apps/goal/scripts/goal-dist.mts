// Manual operator commands for pinned explicit-version Goal installations.
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  DistributionError, installGoal, readArtifactFile, removeGoal, removeGoalData, verifyGoal,
} from "../distribution.mts";

function error(code: string): never {
  throw new DistributionError(code);
}
function flags(args: string[], single: string[], repeatable: string[] = []) {
  const values = new Map<string, string[]>();
  for (let index = 0; index < args.length; index++) {
    const name = args[index];
    if ((!single.includes(name) && !repeatable.includes(name)) || index + 1 >= args.length) {
      error("invalid-arguments");
    }
    const value = args[++index];
    if (!value || value.startsWith("--")) error("invalid-arguments");
    const list = values.get(name) ?? [];
    if (list.length && !repeatable.includes(name)) error("invalid-arguments");
    values.set(name, [...list, value]);
  }
  for (const name of single) {
    if (!values.has(name)) error("invalid-arguments");
  }
  const result: Record<string, string | string[]> = {};
  for (const name of single) result[name] = values.get(name)![0];
  for (const name of repeatable) result[name] = values.get(name) ?? [];
  return result;
}
function main([command, ...args]: string[]) {
  if (!command) error("invalid-arguments");
  if (command === "install") {
    const options = flags(args, ["--root", "--artifact", "--sha256"]);
    console.log(JSON.stringify(installGoal({
      root: options["--root"] as string,
      artifact: readArtifactFile(resolve(options["--artifact"] as string)),
      sha256: options["--sha256"] as string,
    })));
  } else if (command === "verify") {
    const options = flags(args, ["--root", "--version"]);
    console.log(JSON.stringify(
      verifyGoal(options["--root"] as string, options["--version"] as string),
    ));
  } else if (command === "remove") {
    const options = flags(args, ["--root", "--version"], ["--delete-data"]);
    console.log(JSON.stringify(removeGoal(
      options["--root"] as string,
      options["--version"] as string,
      options["--delete-data"] as string[],
    )));
  } else if (command === "remove-data") {
    const options = flags(args, [], ["--dir"]);
    const dirs = options["--dir"] as string[];
    if (!dirs.length) error("invalid-arguments");
    console.log(JSON.stringify(removeGoalData(dirs)));
  } else {
    error("invalid-arguments");
  }
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (cause) {
    const code = cause instanceof DistributionError ? cause.code : "command-failed";
    console.error(`Distribution error: ${code}`);
    process.exitCode = 1;
  }
}
