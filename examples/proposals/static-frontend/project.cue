// Unexecuted compiler sketch. It is not a second admission implementation.
// Intended invocation: cue export project.cue -e manifest --out json
package candidate

_search: {
	kind:        "pixi_lock"
	manifest:    "inputs/pixi.toml"
	lock:        "inputs/pixi.lock"
	environment: "default"
	commands: rg: "bin/rg"
}

manifest: {
	schema_version: 0
	sources: search: _search
	environments: {
		dev: {
			sources: ["search"]
			variables: EDITOR: "vi"
		}
		ci: {
			sources: ["search"]
			variables: CI: "1"
		}
	}
}
