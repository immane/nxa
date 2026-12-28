// Repository-local source shim. The installable Goal 1.0.0 bundle keeps its
// frozen `sdk/protocol.mts` path; source imports resolve to the SDK package.
export * from "../../../sdk/typescript/protocol.mts";
