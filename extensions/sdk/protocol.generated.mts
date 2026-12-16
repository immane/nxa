// Generated from ../protocol/v1.schema.json by scripts/generate-types.mjs.
// Do not edit; run `node extensions/scripts/generate-types.mjs` after schema changes.
export const schemaVersion = 1 as const;
export const definitions = {
  "Discovery": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "protocol",
      "features",
      "models",
      "read_only",
      "limits",
      "epoch"
    ],
    "properties": {
      "protocol": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "min",
          "max"
        ],
        "properties": {
          "min": {
            "type": "integer"
          },
          "max": {
            "type": "integer"
          }
        }
      },
      "features": {
        "type": "array",
        "items": {
          "type": "string",
          "enum": [
            "session.create",
            "run.submit",
            "run.cancel",
            "run.snapshot"
          ]
        }
      },
      "models": {
        "type": "array",
        "items": {
          "type": "string"
        }
      },
      "read_only": {
        "type": "boolean",
        "enum": [
          true
        ]
      },
      "limits": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "max_sessions",
          "max_runs",
          "accepted_runs"
        ],
        "properties": {
          "max_sessions": {
            "type": "integer"
          },
          "max_runs": {
            "type": "integer"
          },
          "accepted_runs": {
            "type": "integer"
          }
        }
      },
      "epoch": {
        "type": "integer"
      }
    }
  },
  "GrantError": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "error"
    ],
    "properties": {
      "error": {
        "type": "string"
      }
    }
  },
  "CreateRequest": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "provider",
      "model"
    ],
    "properties": {
      "provider": {
        "type": "string"
      },
      "model": {
        "type": "string"
      }
    }
  },
  "CreateResponse": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "session"
    ],
    "properties": {
      "session": {
        "type": "string"
      }
    }
  },
  "SubmitRequest": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "input"
    ],
    "properties": {
      "input": {
        "type": "string"
      },
      "profile": {
        "type": "string"
      }
    }
  },
  "SubmitResponse": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "reply",
      "run"
    ],
    "properties": {
      "reply": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "Snapshot": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "session",
      "run",
      "lifecycle",
      "content_truncated"
    ],
    "properties": {
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "lifecycle": {
        "type": "string",
        "enum": [
          "active",
          "finalized"
        ]
      },
      "outcome": {
        "type": "string",
        "enum": [
          "completed",
          "failed",
          "refused",
          "cancelled",
          "limit-reached"
        ]
      },
      "last_sequence": {
        "type": [
          "integer",
          "null"
        ]
      },
      "content_truncated": {
        "type": "boolean"
      },
      "pending_approvals": {
        "type": "array",
        "items": {
          "type": "string"
        }
      },
      "known_outcomes": {
        "type": "array"
      }
    }
  }
} as const;

export type Discovery = {
  protocol: {
    min: number;
    max: number;
  };
  features: Array<"session.create" | "run.submit" | "run.cancel" | "run.snapshot">;
  models: Array<string>;
  read_only: true;
  limits: {
    max_sessions: number;
    max_runs: number;
    accepted_runs: number;
  };
  epoch: number;
};

export type GrantError = {
  error: string;
};

export type CreateRequest = {
  provider: string;
  model: string;
};

export type CreateResponse = {
  session: string;
};

export type SubmitRequest = {
  input: string;
  profile?: string;
};

export type SubmitResponse = {
  reply: string;
  run: string;
};

export type Snapshot = {
  session: string;
  run: string;
  lifecycle: "active" | "finalized";
  outcome?: "completed" | "failed" | "refused" | "cancelled" | "limit-reached";
  last_sequence?: number | null;
  content_truncated: boolean;
  pending_approvals?: Array<string>;
  known_outcomes?: Array<unknown>;
};
