// Generated from ../../protocol/v1.schema.json by extensions/sdk/typescript/scripts/generate-types.mjs.
// Do not edit; run `node extensions/sdk/typescript/scripts/generate-types.mjs` after schema changes.
export const schemaVersion = 1 as const;
export const definitions = {
  "Discovery": {
    "type": "object",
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
          "type": "string"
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
    "required": [
      "reply",
      "run"
    ],
    "properties": {
      "reply": {
        "type": "string",
        "enum": [
          "accepted",
          "busy"
        ]
      },
      "run": {
        "type": "string"
      }
    }
  },
  "CancelRequest": {
    "type": "object",
    "additionalProperties": false,
    "required": [],
    "properties": {}
  },
  "CancelResponse": {
    "type": "object",
    "required": [
      "reply"
    ],
    "properties": {
      "reply": {
        "type": "string",
        "enum": [
          "accepted",
          "already-finalized",
          "busy",
          "stale-or-unknown-target",
          "rejected"
        ]
      },
      "run": {
        "type": "string"
      },
      "error": {
        "type": "string"
      }
    }
  },
  "QueueRequest": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "input",
      "delivery",
      "submission_id"
    ],
    "properties": {
      "input": {
        "type": "string"
      },
      "profile": {
        "type": "string"
      },
      "delivery": {
        "type": "string",
        "enum": [
          "queue"
        ]
      },
      "submission_id": {
        "type": "string"
      }
    }
  },
  "QueueResponse": {
    "type": "object",
    "required": [
      "reply"
    ],
    "properties": {
      "reply": {
        "type": "string",
        "enum": [
          "queued",
          "accepted"
        ]
      },
      "id": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "SteerRequest": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "input",
      "delivery",
      "submission_id",
      "run"
    ],
    "properties": {
      "input": {
        "type": "string"
      },
      "profile": {
        "type": "string"
      },
      "delivery": {
        "type": "string",
        "enum": [
          "steer"
        ]
      },
      "submission_id": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "SteerResponse": {
    "type": "object",
    "required": [
      "reply"
    ],
    "properties": {
      "reply": {
        "type": "string",
        "enum": [
          "steering",
          "accepted"
        ]
      },
      "id": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "RestoreRequest": {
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
  "RestoreResponse": {
    "type": "object",
    "required": [
      "session",
      "restored"
    ],
    "properties": {
      "session": {
        "type": "string"
      },
      "restored": {
        "type": "boolean",
        "enum": [
          true
        ]
      }
    }
  },
  "OutcomeSummary": {
    "type": "object",
    "required": [
      "call",
      "status",
      "effect",
      "evidence"
    ],
    "properties": {
      "call": {
        "type": "string"
      },
      "status": {
        "type": "string",
        "enum": [
          "Succeeded",
          "Failed",
          "Denied",
          "Cancelled",
          "TimedOut",
          "Interrupted"
        ]
      },
      "effect": {
        "type": "string",
        "enum": [
          "NotStarted",
          "KnownNotApplied",
          "KnownApplied",
          "Unknown"
        ]
      },
      "evidence": {
        "type": "string",
        "enum": [
          "HostObserved",
          "PluginReported",
          "Uncertain"
        ]
      }
    }
  },
  "Snapshot": {
    "type": "object",
    "required": [
      "run",
      "lifecycle",
      "outcome",
      "last_sequence",
      "content_truncated",
      "pending_approvals",
      "known_outcomes"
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
        "type": [
          "string",
          "null"
        ],
        "enum": [
          "completed",
          "failed",
          "refused",
          "cancelled",
          "limit-reached",
          null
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
        "type": "array",
        "items": {
          "$ref": "#/definitions/OutcomeSummary"
        }
      }
    }
  },
  "ProjectedEvent": {
    "type": "object",
    "required": [
      "epoch",
      "session",
      "run",
      "cursor",
      "source_sequence",
      "kind",
      "terminal",
      "detail"
    ],
    "properties": {
      "epoch": {
        "type": "integer"
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "cursor": {
        "type": "integer"
      },
      "source_sequence": {
        "type": "integer"
      },
      "kind": {
        "type": "string",
        "enum": [
          "run.started",
          "usage.updated",
          "context.reduced",
          "approval.required",
          "run.finished"
        ]
      },
      "terminal": {
        "type": "boolean"
      },
      "detail": {
        "type": "object"
      }
    }
  },
  "StdioProtocolRange": {
    "type": "object",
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
  "StdioHello": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "protocol",
      "client"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "hello"
        ]
      },
      "protocol": {
        "$ref": "#/definitions/StdioProtocolRange"
      },
      "client": {
        "type": "string"
      }
    }
  },
  "StdioReady": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "protocol",
      "server",
      "capabilities",
      "limits"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "ready"
        ]
      },
      "protocol": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "server": {
        "type": "string"
      },
      "capabilities": {
        "type": "array",
        "items": {
          "type": "string"
        }
      },
      "limits": {
        "type": "object",
        "required": [
          "max_frame_bytes",
          "max_pending_requests",
          "max_sessions"
        ],
        "properties": {
          "max_frame_bytes": {
            "type": "integer"
          },
          "max_pending_requests": {
            "type": "integer"
          },
          "max_sessions": {
            "type": "integer"
          }
        }
      },
      "execution": {
        "oneOf": [
          {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "backend",
              "permission_mode"
            ],
            "properties": {
              "backend": {
                "type": "string",
                "enum": [
                  "local"
                ]
              },
              "permission_mode": {
                "type": "string",
                "enum": [
                  "strict",
                  "development",
                  "unrestricted"
                ]
              }
            }
          },
          {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "backend",
              "permission_mode"
            ],
            "properties": {
              "backend": {
                "type": "string",
                "enum": [
                  "none",
                  "container"
                ]
              },
              "permission_mode": {
                "type": "null"
              }
            }
          }
        ]
      },
      "workspace": {
        "type": [
          "object",
          "null"
        ],
        "properties": {
          "root": {
            "type": [
              "string",
              "null"
            ]
          },
          "execution": {
            "type": "string"
          }
        }
      }
    }
  },
  "StdioProtocolError": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "code"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "protocol-error"
        ]
      },
      "code": {
        "type": "string"
      },
      "message": {
        "type": "string"
      },
      "supported": {
        "$ref": "#/definitions/StdioProtocolRange"
      }
    }
  },
  "StdioSessionCreateRequest": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "op"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "request"
        ]
      },
      "id": {
        "type": "string"
      },
      "op": {
        "type": "string",
        "enum": [
          "session.create"
        ]
      },
      "model": {
        "type": [
          "string",
          "null"
        ]
      },
      "project_root": {
        "type": [
          "string",
          "null"
        ]
      },
      "helpers": {
        "type": "boolean"
      }
    }
  },
  "StdioSubmitRequest": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "op",
      "request",
      "session",
      "input",
      "profile"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "request"
        ]
      },
      "id": {
        "type": "string"
      },
      "op": {
        "type": "string",
        "enum": [
          "submit"
        ]
      },
      "request": {
        "type": "string"
      },
      "session": {
        "type": "string"
      },
      "input": {
        "type": "string"
      },
      "profile": {
        "type": "string"
      },
      "read_only": {
        "type": "boolean"
      },
      "skill": {
        "type": "string"
      },
      "model": {
        "type": "string"
      },
      "images": {
        "type": "array",
        "items": {
          "type": "object",
          "required": [
            "mime",
            "base64"
          ],
          "properties": {
            "mime": {
              "type": "string"
            },
            "base64": {
              "type": "string"
            }
          }
        }
      }
    }
  },
  "StdioCancelRequest": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "op",
      "request",
      "run"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "request"
        ]
      },
      "id": {
        "type": "string"
      },
      "op": {
        "type": "string",
        "enum": [
          "cancel"
        ]
      },
      "request": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "StdioSnapshotRequest": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "op",
      "request",
      "run"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "request"
        ]
      },
      "id": {
        "type": "string"
      },
      "op": {
        "type": "string",
        "enum": [
          "snapshot"
        ]
      },
      "request": {
        "type": "string"
      },
      "run": {
        "type": "string"
      }
    }
  },
  "WireError": {
    "type": "object",
    "required": [
      "category",
      "code",
      "retry"
    ],
    "properties": {
      "category": {
        "type": "string"
      },
      "code": {
        "type": "string"
      },
      "message": {
        "type": "string"
      },
      "retry": {
        "type": "string",
        "enum": [
          "do-not-retry",
          "retry-after-backoff",
          "safe-to-retry"
        ]
      }
    }
  },
  "StdioReplyFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "reply"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "reply"
        ]
      },
      "id": {
        "type": "string"
      },
      "reply": {
        "type": "string",
        "enum": [
          "accepted",
          "rejected",
          "finalized",
          "stale",
          "busy"
        ]
      },
      "error": {
        "$ref": "#/definitions/WireError"
      },
      "result": {
        "type": "object"
      }
    }
  },
  "StdioSnapshot": {
    "type": "object",
    "required": [
      "session",
      "run",
      "lifecycle",
      "outcome",
      "last_sequence",
      "content_truncated",
      "pending_approvals",
      "known_outcomes"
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
        "type": [
          "string",
          "null"
        ],
        "enum": [
          "completed",
          "failed",
          "refused",
          "cancelled",
          "limit-reached",
          null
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
        "type": "array",
        "items": {
          "$ref": "#/definitions/OutcomeSummary"
        }
      }
    }
  },
  "StdioReplyWithSnapshot": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "id",
      "reply",
      "result"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "reply"
        ]
      },
      "id": {
        "type": "string"
      },
      "reply": {
        "type": "string",
        "enum": [
          "accepted"
        ]
      },
      "result": {
        "$ref": "#/definitions/StdioSnapshot"
      }
    }
  },
  "EventError": {
    "type": "object",
    "required": [
      "category",
      "message",
      "retry"
    ],
    "properties": {
      "category": {
        "type": "string"
      },
      "message": {
        "type": "string"
      },
      "retry": {
        "type": "string",
        "enum": [
          "do-not-retry",
          "retry-after-backoff",
          "safe-to-retry"
        ]
      },
      "correlation": {
        "type": "array",
        "items": {
          "type": "object",
          "required": [
            "key",
            "value"
          ],
          "properties": {
            "key": {
              "type": "string"
            },
            "value": {
              "type": "string"
            }
          }
        }
      }
    }
  },
  "StdioRunStartedFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "request"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "run-started"
            ]
          },
          "request": {
            "type": "string"
          }
        }
      }
    }
  },
  "StdioModelRequestStartedFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "turn",
          "purpose",
          "estimate_scale_millis",
          "context_trigger_percent",
          "context_target_percent",
          "compaction_strategy",
          "projected_tool_outputs"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "model-request-started"
            ]
          },
          "turn": {
            "type": "string"
          },
          "purpose": {
            "type": "string",
            "enum": [
              "task",
              "summary"
            ]
          },
          "estimated_input_tokens": {
            "type": [
              "integer",
              "null"
            ]
          },
          "raw_estimated_input_tokens": {
            "type": [
              "integer",
              "null"
            ]
          },
          "estimate_scale_millis": {
            "type": "integer"
          },
          "context_window_tokens": {
            "type": [
              "integer",
              "null"
            ]
          },
          "context_trigger_percent": {
            "type": "integer"
          },
          "context_target_percent": {
            "type": "integer"
          },
          "compaction_strategy": {
            "type": "string",
            "enum": [
              "summarize",
              "truncate"
            ]
          },
          "max_output_tokens": {
            "type": [
              "integer",
              "null"
            ]
          },
          "projected_tool_outputs": {
            "type": "integer"
          }
        }
      }
    }
  },
  "StdioAssistantTextFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "turn",
          "item",
          "text"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "assistant-text"
            ]
          },
          "turn": {
            "type": "string"
          },
          "item": {
            "type": "string"
          },
          "text": {
            "type": "string"
          }
        }
      }
    }
  },
  "StdioModelRequestFinishedFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "turn",
          "response_validated"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "model-request-finished"
            ]
          },
          "turn": {
            "type": "string"
          },
          "response_validated": {
            "type": "boolean"
          }
        }
      }
    }
  },
  "StdioUsageFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "finality"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "usage"
            ]
          },
          "finality": {
            "type": "string",
            "enum": [
              "Provisional",
              "Final"
            ]
          },
          "input": {
            "type": [
              "integer",
              "null"
            ]
          },
          "output": {
            "type": [
              "integer",
              "null"
            ]
          },
          "cache_read": {
            "type": [
              "integer",
              "null"
            ]
          },
          "cache_write": {
            "type": [
              "integer",
              "null"
            ]
          }
        }
      }
    }
  },
  "StdioContextReducedFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "method",
          "removed_items",
          "retained_items",
          "item_limit",
          "retained_bytes",
          "byte_limit"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "context-reduced"
            ]
          },
          "method": {
            "type": "string",
            "enum": [
              "bounded-history",
              "combined",
              "initial-history-omission",
              "summarize",
              "truncate",
              "summary-failed"
            ]
          },
          "removed_items": {
            "type": "integer"
          },
          "retained_items": {
            "type": "integer"
          },
          "item_limit": {
            "type": "integer"
          },
          "retained_bytes": {
            "type": "integer"
          },
          "byte_limit": {
            "type": "integer"
          }
        }
      }
    }
  },
  "StdioRunFinishedFrame": {
    "type": "object",
    "required": [
      "v",
      "kind",
      "session",
      "run",
      "seq",
      "payload"
    ],
    "properties": {
      "v": {
        "type": "integer",
        "enum": [
          1
        ]
      },
      "kind": {
        "type": "string",
        "enum": [
          "event"
        ]
      },
      "session": {
        "type": "string"
      },
      "run": {
        "type": "string"
      },
      "seq": {
        "type": "integer"
      },
      "payload": {
        "type": "object",
        "required": [
          "type",
          "outcome",
          "persistence",
          "error",
          "persistence_error"
        ],
        "properties": {
          "type": {
            "type": "string",
            "enum": [
              "run-finished"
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
          "persistence": {
            "type": "string",
            "enum": [
              "Ephemeral",
              "Saved",
              "SaveFailed"
            ]
          },
          "error": {
            "oneOf": [
              {
                "$ref": "#/definitions/EventError"
              },
              {
                "type": "null"
              }
            ]
          },
          "persistence_error": {
            "oneOf": [
              {
                "$ref": "#/definitions/EventError"
              },
              {
                "type": "null"
              }
            ]
          }
        }
      }
    }
  },
  "StdioEventFrame": {
    "oneOf": [
      {
        "$ref": "#/definitions/StdioRunStartedFrame"
      },
      {
        "$ref": "#/definitions/StdioModelRequestStartedFrame"
      },
      {
        "$ref": "#/definitions/StdioAssistantTextFrame"
      },
      {
        "$ref": "#/definitions/StdioModelRequestFinishedFrame"
      },
      {
        "$ref": "#/definitions/StdioUsageFrame"
      },
      {
        "$ref": "#/definitions/StdioContextReducedFrame"
      },
      {
        "$ref": "#/definitions/StdioRunFinishedFrame"
      }
    ]
  },
  "StdioRequestFrame": {
    "oneOf": [
      {
        "$ref": "#/definitions/StdioSessionCreateRequest"
      },
      {
        "$ref": "#/definitions/StdioSubmitRequest"
      },
      {
        "$ref": "#/definitions/StdioCancelRequest"
      },
      {
        "$ref": "#/definitions/StdioSnapshotRequest"
      }
    ]
  }
} as const;

export type Discovery = {
  protocol: {
    min: number;
    max: number;
  };
  features: Array<string>;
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
  reply: "accepted" | "busy";
  run: string;
};

export type CancelRequest = Record<string, never>;

export type CancelResponse = {
  reply: "accepted" | "already-finalized" | "busy" | "stale-or-unknown-target" | "rejected";
  run?: string;
  error?: string;
};

export type QueueRequest = {
  input: string;
  profile?: string;
  delivery: "queue";
  submission_id: string;
};

export type QueueResponse = {
  reply: "queued" | "accepted";
  id?: string;
  run?: string;
};

export type SteerRequest = {
  input: string;
  profile?: string;
  delivery: "steer";
  submission_id: string;
  run: string;
};

export type SteerResponse = {
  reply: "steering" | "accepted";
  id?: string;
  run?: string;
};

export type RestoreRequest = {
  provider: string;
  model: string;
};

export type RestoreResponse = {
  session: string;
  restored: true;
};

export type OutcomeSummary = {
  call: string;
  status: "Succeeded" | "Failed" | "Denied" | "Cancelled" | "TimedOut" | "Interrupted";
  effect: "NotStarted" | "KnownNotApplied" | "KnownApplied" | "Unknown";
  evidence: "HostObserved" | "PluginReported" | "Uncertain";
};

export type Snapshot = {
  session?: string;
  run: string;
  lifecycle: "active" | "finalized";
  outcome: "completed" | "failed" | "refused" | "cancelled" | "limit-reached" | null;
  last_sequence: number | null;
  content_truncated: boolean;
  pending_approvals: Array<string>;
  known_outcomes: Array<OutcomeSummary>;
};

export type ProjectedEvent = {
  epoch: number;
  session: string;
  run: string;
  cursor: number;
  source_sequence: number;
  kind: "run.started" | "usage.updated" | "context.reduced" | "approval.required" | "run.finished";
  terminal: boolean;
  detail: Record<string, unknown>;
};

export type StdioProtocolRange = {
  min: number;
  max: number;
};

export type StdioHello = {
  v: 1;
  kind: "hello";
  protocol: StdioProtocolRange;
  client: string;
};

export type StdioReady = {
  v: 1;
  kind: "ready";
  protocol: 1;
  server: string;
  capabilities: Array<string>;
  limits: {
    max_frame_bytes: number;
    max_pending_requests: number;
    max_sessions: number;
  };
  execution?: {
    backend: "local";
    permission_mode: "strict" | "development" | "unrestricted";
  } | {
    backend: "none" | "container";
    permission_mode: null;
  };
  workspace?: {
    root?: string | null;
    execution?: string;
  } | null;
};

export type StdioProtocolError = {
  v: 1;
  kind: "protocol-error";
  code: string;
  message?: string;
  supported?: StdioProtocolRange;
};

export type StdioSessionCreateRequest = {
  v: 1;
  kind: "request";
  id: string;
  op: "session.create";
  model?: string | null;
  project_root?: string | null;
  helpers?: boolean;
};

export type StdioSubmitRequest = {
  v: 1;
  kind: "request";
  id: string;
  op: "submit";
  request: string;
  session: string;
  input: string;
  profile: string;
  read_only?: boolean;
  skill?: string;
  model?: string;
  images?: Array<{
    mime: string;
    base64: string;
  }>;
};

export type StdioCancelRequest = {
  v: 1;
  kind: "request";
  id: string;
  op: "cancel";
  request: string;
  run: string;
};

export type StdioSnapshotRequest = {
  v: 1;
  kind: "request";
  id: string;
  op: "snapshot";
  request: string;
  run: string;
};

export type WireError = {
  category: string;
  code: string;
  message?: string;
  retry: "do-not-retry" | "retry-after-backoff" | "safe-to-retry";
};

export type StdioReplyFrame = {
  v: 1;
  kind: "reply";
  id: string;
  reply: "accepted" | "rejected" | "finalized" | "stale" | "busy";
  error?: WireError;
  result?: Record<string, unknown>;
};

export type StdioSnapshot = {
  session: string;
  run: string;
  lifecycle: "active" | "finalized";
  outcome: "completed" | "failed" | "refused" | "cancelled" | "limit-reached" | null;
  last_sequence: number | null;
  content_truncated: boolean;
  pending_approvals: Array<string>;
  known_outcomes: Array<OutcomeSummary>;
};

export type StdioReplyWithSnapshot = {
  v: 1;
  kind: "reply";
  id: string;
  reply: "accepted";
  result: StdioSnapshot;
};

export type EventError = {
  category: string;
  message: string;
  retry: "do-not-retry" | "retry-after-backoff" | "safe-to-retry";
  correlation?: Array<{
    key: string;
    value: string;
  }>;
};

export type StdioRunStartedFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "run-started";
    request: string;
  };
};

export type StdioModelRequestStartedFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "model-request-started";
    turn: string;
    purpose: "task" | "summary";
    estimated_input_tokens?: number | null;
    raw_estimated_input_tokens?: number | null;
    estimate_scale_millis: number;
    context_window_tokens?: number | null;
    context_trigger_percent: number;
    context_target_percent: number;
    compaction_strategy: "summarize" | "truncate";
    max_output_tokens?: number | null;
    projected_tool_outputs: number;
  };
};

export type StdioAssistantTextFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "assistant-text";
    turn: string;
    item: string;
    text: string;
  };
};

export type StdioModelRequestFinishedFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "model-request-finished";
    turn: string;
    response_validated: boolean;
  };
};

export type StdioUsageFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "usage";
    finality: "Provisional" | "Final";
    input?: number | null;
    output?: number | null;
    cache_read?: number | null;
    cache_write?: number | null;
  };
};

export type StdioContextReducedFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "context-reduced";
    method: "bounded-history" | "combined" | "initial-history-omission" | "summarize" | "truncate" | "summary-failed";
    removed_items: number;
    retained_items: number;
    item_limit: number;
    retained_bytes: number;
    byte_limit: number;
  };
};

export type StdioRunFinishedFrame = {
  v: 1;
  kind: "event";
  session: string;
  run: string;
  seq: number;
  payload: {
    type: "run-finished";
    outcome: "completed" | "failed" | "refused" | "cancelled" | "limit-reached";
    persistence: "Ephemeral" | "Saved" | "SaveFailed";
    error: EventError | null;
    persistence_error: EventError | null;
  };
};

export type StdioEventFrame = StdioRunStartedFrame | StdioModelRequestStartedFrame | StdioAssistantTextFrame | StdioModelRequestFinishedFrame | StdioUsageFrame | StdioContextReducedFrame | StdioRunFinishedFrame;

export type StdioRequestFrame = StdioSessionCreateRequest | StdioSubmitRequest | StdioCancelRequest | StdioSnapshotRequest;
