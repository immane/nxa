# Container execution over MCP

**Status: proposal.** No MCP server binary, new tools, or Docker service
launcher described here ships today. Prioritize exposing NXA execution to
external clients, then evaluate running third-party MCP services in Docker.
Neither direction requires a general Docker management API.

## Stage A: NXA as an MCP server

Provide an optional standalone `nxa-container-mcp` executable over local
stdio. An external coding agent can use the [container backend](../design/11-container-execution.md)
without starting the Web UI or configuring an NXA model provider. Keep MCP
dependencies out of default builds. Evaluate a separate workspace crate for
the adapter; keep container creation, execution and cleanup in `nxa-container`.

The operator selects the workspace, grants, images, network policy, allocation
and maximum access mode at startup. Requests cannot expand those permissions.
The adapter must enforce equivalent runtime authorization before dispatch;
an MCP connection or a tool listing is not approval to execute a command.
Start with Plan access unless the operator explicitly enables Build.

| Proposed tool | Purpose | Access |
| --- | --- | --- |
| `workspace_list` | Page through authorized projects and effective permissions | Plan, Build |
| `workspace_read`, `workspace_search` | Inspect files in authorized projects | Plan, Build |
| `workspace_write`, `workspace_patch` | Edit writable project files | Build |
| `container_exec` | Execute a bounded command in the selected workload | Build |
| `container_status` | Report readiness, mode and allocation without host secrets | Plan, Build |

Use the [Task 18 allocation model](18-shared-and-remote-environments.md).
Shared is one trust domain: Shell can access other mounted projects within
mount permissions. Dedicated limits visibility through separate mounts.
Never accept arbitrary host paths, Docker flags or socket access from a client.

Start with one client per server process. Hold a workload lease for each
admitted call through completion, including outstanding work after cancellation.
Reject stale dispatch scopes and report uncertain effects without retrying
mutations. On disconnect, release only resources owned by that process.
The current manager is process-local; separate MCP launches cannot share a
running NXA server's allocation. Respect existing ownership locks and capacity.

### Acceptance

- A local test client can initialize, discover tools and read a granted file.
  Plan denies writes and commands even when invoked directly by name.
- Build can edit a writable fixture and run a command. Read-only grants,
  out-of-scope paths and attempts to change host configuration fail closed.
- Exercise concurrent calls, cancellation, disconnect, output limits, stale
  scopes and cleanup failure. Verify protocol output is separate from logs.
- Confirm ordinary local builds and the existing MCP bridge still work.

## Stage B: NXA as a client of containerized MCP services

Evaluate a Docker launch option for the existing [MCP bridge](../../plugins/README.md#select-mcp-services-and-tools).
Run each service in a separate workload from the project's development
container. Use operator-approved images, explicit mounts, bounded resources
and a service-specific network policy. Preserve tool selection, schema
validation and approval behavior from the [plugin design](../design/04-tool-plugins.md).
Test startup failure, service exit, cancellation and cleanup with a local
fixture. A failed container launch must not silently run the service locally.

## Sequencing and open decisions

Consider Stage A after the beta.3 frontend work, alongside the proposed
beta.4 workspace-root milestone. This is not a release dependency. Rough
estimates: 4–8 person-days for Stage A and another 3–6 for Stage B.
Decide how interactive approvals reach the operator before enabling tools
that require them. Defer restart/rebuild tools until separate administrative
authorization and active-run coordination exist. Cross-client sharing would
require a common backend owner and is a separate proposal.
