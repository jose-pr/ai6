import 'package:a2ui_core/a2ui_core.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';

/// The AI6 A2UI v1.0 catalog identifier.
const ai6CatalogId = 'dev.coqui.ai6/views/1.0';

/// AI6's A2UI v1.0 catalog document (`dev.coqui.ai6/views/1.0`), matching
/// `crates/universal-exports/src/moneypenny/a2ui/ai6_views_catalog.json`.
// ignore: lines_longer_than_80_chars
const Map<String, Object?> ai6CatalogDocument = <String, Object?>{
  '\$schema': 'https://json-schema.org/draft/2020-12/schema',
  '\$id': 'https://dev.coqui.ai6/views/1.0/catalog.json',
  'protocolVersion': '1.0',
  'title': 'AI6 Views Catalog',
  'description': 'Strict A2UI v1.0 catalog for Moneypenny and AI6 agent views rendered natively in Outer Office. All functions are pure and rendererOnly.',
  'catalogId': 'dev.coqui.ai6/views/1.0',
  'instructions': 'Build views using Ai6View as the root component (id "root"). Use Column and Row to compose content blocks (Ai6Text, Ai6Table, Ai6KeyValues, Ai6Chart, Ai6Schedule, Ai6Graph, Ai6Svg, Ai6Card, Ai6Timeline, Ai6Diff, Ai6Form). All component ids must be valid UAX #31 identifiers. Never include outside links or scripts; links in Markdown, schedule rows, and graph nodes must be app:/ routes.',
  'components': <String, Object?>{
    'Ai6View': <String, Object?>{
      'type': 'object',
      'description': 'Top-level view container with an optional title and child components.',
      'allowedParents': <Object?>['Surface'],
      'allowedChildren': <Object?>[
        'Column',
        'Row',
        'Ai6Text',
        'Ai6Table',
        'Ai6KeyValues',
        'Ai6Chart',
        'Ai6Schedule',
        'Ai6Graph',
        'Ai6Svg',
        'Ai6Card',
        'Ai6Timeline',
        'Ai6Diff',
        'Ai6Form',
      ],
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6View'},
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
              'description': 'Optional heading displayed above the view.',
            },
            'children': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ChildList',
              'description': 'Child components arranged vertically.',
            },
          },
          'required': <Object?>['component', 'children'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Column': <String, Object?>{
      'type': 'object',
      'description': 'Vertical layout container.',
      'allowedChildren': <Object?>[
        'Column',
        'Row',
        'Ai6Text',
        'Ai6Table',
        'Ai6KeyValues',
        'Ai6Chart',
        'Ai6Schedule',
        'Ai6Graph',
        'Ai6Svg',
        'Ai6Card',
        'Ai6Timeline',
        'Ai6Diff',
        'Ai6Form',
      ],
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Column'},
            'children': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ChildList',
            },
            'justify': <String, Object?>{
              'type': 'string',
              'enum': <Object?>[
                'start',
                'center',
                'end',
                'spaceBetween',
                'spaceAround',
                'spaceEvenly',
              ],
            },
            'align': <String, Object?>{
              'type': 'string',
              'enum': <Object?>['start', 'center', 'end', 'stretch'],
            },
          },
          'required': <Object?>['component', 'children'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Row': <String, Object?>{
      'type': 'object',
      'description': 'Horizontal layout container.',
      'allowedChildren': <Object?>[
        'Column',
        'Row',
        'Ai6Text',
        'Ai6Table',
        'Ai6KeyValues',
        'Ai6Chart',
        'Ai6Schedule',
        'Ai6Graph',
        'Ai6Svg',
        'Ai6Card',
        'Ai6Timeline',
        'Ai6Diff',
        'Ai6Form',
      ],
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Row'},
            'children': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ChildList',
            },
            'justify': <String, Object?>{
              'type': 'string',
              'enum': <Object?>[
                'start',
                'center',
                'end',
                'spaceBetween',
                'spaceAround',
                'spaceEvenly',
              ],
            },
            'align': <String, Object?>{
              'type': 'string',
              'enum': <Object?>['start', 'center', 'end', 'stretch'],
            },
          },
          'required': <Object?>['component', 'children'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Text': <String, Object?>{
      'type': 'object',
      'description':
          'Markdown prose block with headings, lists, code, and app:/ links.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Text'},
            'markdown': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['component', 'markdown'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Table': <String, Object?>{
      'type': 'object',
      'description':
          'Structured table with typed column headers and scalar rows.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Table'},
            'columns': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicStringList',
            },
            'rows': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'items': <String, Object?>{
                    'type': 'array',
                    'items': <String, Object?>{'\$ref': '#/\$defs/ScalarValue'},
                  },
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'columns', 'rows'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6KeyValues': <String, Object?>{
      'type': 'object',
      'description': 'Key-value summary pairs.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6KeyValues'},
            'items': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'minItems': 1,
                  'items': <String, Object?>{'\$ref': '#/\$defs/KeyValuePair'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'items'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Chart': <String, Object?>{
      'type': 'object',
      'description': 'Bar, line, or pie chart drawn natively with fl_chart.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Chart'},
            'chart': <String, Object?>{
              'type': 'string',
              'enum': <Object?>['bar', 'line', 'pie'],
            },
            'stacked': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
              'default': false,
            },
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'x_label': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'y_label': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'series': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'minItems': 1,
                  'items': <String, Object?>{'\$ref': '#/\$defs/ChartSeries'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'chart', 'series'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Schedule': <String, Object?>{
      'type': 'object',
      'description':
          'Gantt-style bars over time (RFC 3339 timestamps or numbers).',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Schedule'},
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'rows': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'minItems': 1,
                  'items': <String, Object?>{'\$ref': '#/\$defs/ScheduleRow'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'rows'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Graph': <String, Object?>{
      'type': 'object',
      'description':
          'Directed node-and-edge graph with layered or tree layout.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Graph'},
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'layout': <String, Object?>{
              'type': 'string',
              'enum': <Object?>['layered', 'tree'],
            },
            'nodes': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'minItems': 1,
                  'items': <String, Object?>{'\$ref': '#/\$defs/GraphNode'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
            'edges': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'items': <String, Object?>{'\$ref': '#/\$defs/GraphEdge'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'nodes'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Svg': <String, Object?>{
      'type': 'object',
      'description':
          'Static SVG diagram passing the strict SVG allow-list sanitizer.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Svg'},
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'svg': <String, Object?>{'type': 'string'},
          },
          'required': <Object?>['component', 'title', 'svg'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Card': <String, Object?>{
      'type': 'object',
      'description': 'Entity summary card linking into an app page (mission, station, or theater).',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Card'},
            'card': <String, Object?>{
              'type': 'string',
              'enum': <Object?>['mission', 'station', 'theater'],
            },
            'entityId': <String, Object?>{
              'type': 'string',
              'description': 'Identifier of the mission, station, or theater.',
            },
            'operation_id': <String, Object?>{
              'type': 'string',
              'description':
                  'Operation identifier (required when card is "mission").',
            },
            'state': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'fields': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'items': <String, Object?>{'\$ref': '#/\$defs/KeyValuePair'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'card', 'entityId'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Timeline': <String, Object?>{
      'type': 'object',
      'description':
          'Chronological timeline of events with Unix second timestamps.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Timeline'},
            'items': <String, Object?>{
              'oneOf': <Object?>[
                <String, Object?>{
                  'type': 'array',
                  'minItems': 1,
                  'items': <String, Object?>{'\$ref': '#/\$defs/TimelineItem'},
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
                },
                <String, Object?>{
                  '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
                },
              ],
            },
          },
          'required': <Object?>['component', 'items'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Diff': <String, Object?>{
      'type': 'object',
      'description': 'Line-by-line before/after diff.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Diff'},
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'before': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'after': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['component', 'before', 'after'],
        },
      ],
      'unevaluatedProperties': false,
    },
    'Ai6Form': <String, Object?>{
      'type': 'object',
      'description': 'Interactive draft form backed by a guatiao-intake schema for a propose_* tool.',
      'allOf': <Object?>[
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/ComponentCommon',
        },
        <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'component': <String, Object?>{'const': 'Ai6Form'},
            'tool': <String, Object?>{
              'type': 'string',
              'description':
                  'Name of the propose_* tool whose input this form drafts.',
            },
            'title': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'schema': <String, Object?>{
              'type': 'object',
              'description': 'A guatiao-intake JSON Schema describing the editable fields.',
            },
            'form': <String, Object?>{
              'type': 'object',
              'description': 'Optional guatiao-intake form layout document.',
            },
            'value': <String, Object?>{
              'type': 'object',
              'description': 'Optional initial field values.',
            },
            'fixed': <String, Object?>{
              'type': 'object',
              'description': 'Fixed inputs sent alongside submitted values.',
            },
          },
          'required': <Object?>['component', 'tool', 'title', 'schema'],
        },
      ],
      'unevaluatedProperties': false,
    },
  },
  'functions': <String, Object?>{
    'required': <String, Object?>{
      'type': 'object',
      'description': 'Checks that the value is not null, undefined, or empty.',
      'returnType': 'validationResult',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'required'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{'description': 'The value to check.'},
          },
          'required': <Object?>['value'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'regex': <String, Object?>{
      'type': 'object',
      'description':
          'Checks that the value matches a portable A2UI regex pattern.',
      'returnType': 'validationResult',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'regex'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'pattern': <String, Object?>{'type': 'string', 'maxLength': 256},
          },
          'required': <Object?>['value', 'pattern'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'length': <String, Object?>{
      'type': 'object',
      'description': 'Checks string length constraints.',
      'returnType': 'validationResult',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'length'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'min': <String, Object?>{'type': 'integer', 'minimum': 0},
            'max': <String, Object?>{'type': 'integer', 'minimum': 0},
          },
          'required': <Object?>['value'],
          'anyOf': <Object?>[
            <String, Object?>{
              'required': <Object?>['min'],
            },
            <String, Object?>{
              'required': <Object?>['max'],
            },
          ],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'numeric': <String, Object?>{
      'type': 'object',
      'description': 'Checks numeric range constraints.',
      'returnType': 'validationResult',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'numeric'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'min': <String, Object?>{'type': 'number'},
            'max': <String, Object?>{'type': 'number'},
          },
          'required': <Object?>['value'],
          'anyOf': <Object?>[
            <String, Object?>{
              'required': <Object?>['min'],
            },
            <String, Object?>{
              'required': <Object?>['max'],
            },
          ],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'email': <String, Object?>{
      'type': 'object',
      'description': 'Checks that the value is a valid email address.',
      'returnType': 'validationResult',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'email'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['value'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'formatString': <String, Object?>{
      'type': 'object',
      'description': 'Interpolates data model paths and pure catalog functions into a string.',
      'returnType': 'string',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'formatString'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['value'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'formatNumber': <String, Object?>{
      'type': 'object',
      'description':
          'Formats a number with optional grouping and decimal precision.',
      'returnType': 'string',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'formatNumber'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'decimals': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'grouping': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
            },
          },
          'required': <Object?>['value'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'formatCurrency': <String, Object?>{
      'type': 'object',
      'description': 'Formats a number as a currency string.',
      'returnType': 'string',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'formatCurrency'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'currency': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'decimals': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'grouping': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
            },
          },
          'required': <Object?>['value', 'currency'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'formatDate': <String, Object?>{
      'type': 'object',
      'description': 'Formats a timestamp using a TR35 date pattern.',
      'returnType': 'string',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'formatDate'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicValue',
            },
            'format': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['value', 'format'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'pluralize': <String, Object?>{
      'type': 'object',
      'description': 'Selects a localized plural form from CLDR categories.',
      'returnType': 'string',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'pluralize'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
            },
            'zero': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'one': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'two': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'few': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'many': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
            'other': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
            },
          },
          'required': <Object?>['value', 'other'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'and': <String, Object?>{
      'type': 'object',
      'description': 'Logical AND of a list of booleans.',
      'returnType': 'boolean',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'and'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'values': <String, Object?>{
              'type': 'array',
              'items': <String, Object?>{
                '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
              },
              'minItems': 2,
            },
          },
          'required': <Object?>['values'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'or': <String, Object?>{
      'type': 'object',
      'description': 'Logical OR of a list of booleans.',
      'returnType': 'boolean',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'or'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'values': <String, Object?>{
              'type': 'array',
              'items': <String, Object?>{
                '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
              },
              'minItems': 2,
            },
          },
          'required': <Object?>['values'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
    'not': <String, Object?>{
      'type': 'object',
      'description': 'Logical negation of a boolean.',
      'returnType': 'boolean',
      'allowedCallers': 'rendererOnly',
      'requiresUserActivation': false,
      'properties': <String, Object?>{
        '@call': <String, Object?>{'const': 'not'},
        'args': <String, Object?>{
          'type': 'object',
          'properties': <String, Object?>{
            'value': <String, Object?>{
              '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicBoolean',
            },
          },
          'required': <Object?>['value'],
          'unevaluatedProperties': false,
        },
      },
      'required': <Object?>['@call', 'args'],
    },
  },
  '\$defs': <String, Object?>{
    'ScalarValue': <String, Object?>{
      'description': 'A scalar value (string, number, boolean, or null), data binding, or function call.',
      'oneOf': <Object?>[
        <String, Object?>{'type': 'string'},
        <String, Object?>{'type': 'number'},
        <String, Object?>{'type': 'boolean'},
        <String, Object?>{'type': 'null'},
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
        },
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
        },
      ],
    },
    'KeyValuePair': <String, Object?>{
      'type': 'object',
      'description': 'A labelled scalar entry.',
      'properties': <String, Object?>{
        'key': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'value': <String, Object?>{'\$ref': '#/\$defs/ScalarValue'},
      },
      'required': <Object?>['key', 'value'],
      'unevaluatedProperties': false,
    },
    'ChartPoint': <String, Object?>{
      'type': 'object',
      'description': 'A single (x, y) point in a chart series.',
      'properties': <String, Object?>{
        'x': <String, Object?>{'\$ref': '#/\$defs/ScalarValue'},
        'y': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
        },
      },
      'required': <Object?>['x', 'y'],
      'unevaluatedProperties': false,
    },
    'ChartSeries': <String, Object?>{
      'type': 'object',
      'description': 'A named series of chart points.',
      'properties': <String, Object?>{
        'name': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'points': <String, Object?>{
          'type': 'array',
          'minItems': 1,
          'items': <String, Object?>{'\$ref': '#/\$defs/ChartPoint'},
        },
      },
      'required': <Object?>['name', 'points'],
      'unevaluatedProperties': false,
    },
    'ScheduleTime': <String, Object?>{
      'description': 'An RFC 3339 timestamp string or numeric coordinate, or binding/call.',
      'oneOf': <Object?>[
        <String, Object?>{'type': 'string'},
        <String, Object?>{'type': 'number'},
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DataBinding',
        },
        <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/FunctionCall',
        },
      ],
    },
    'ScheduleRow': <String, Object?>{
      'type': 'object',
      'description': 'One bar of a schedule from start to end.',
      'properties': <String, Object?>{
        'label': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'start': <String, Object?>{'\$ref': '#/\$defs/ScheduleTime'},
        'end': <String, Object?>{'\$ref': '#/\$defs/ScheduleTime'},
        'state': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'link': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
      },
      'required': <Object?>['label', 'start', 'end'],
      'unevaluatedProperties': false,
    },
    'GraphNode': <String, Object?>{
      'type': 'object',
      'description': 'A node in an Ai6Graph.',
      'properties': <String, Object?>{
        'id': <String, Object?>{'type': 'string'},
        'label': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'kind': <String, Object?>{
          'type': 'string',
          'enum': <Object?>[
            'operation',
            'station',
            'theater',
            'mission',
            'run',
            'agent',
            'other',
          ],
        },
        'state': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'link': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
      },
      'required': <Object?>['id', 'label'],
      'unevaluatedProperties': false,
    },
    'GraphEdge': <String, Object?>{
      'type': 'object',
      'description': 'A directed edge in an Ai6Graph.',
      'properties': <String, Object?>{
        'from': <String, Object?>{'type': 'string'},
        'to': <String, Object?>{'type': 'string'},
        'label': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
      },
      'required': <Object?>['from', 'to'],
      'unevaluatedProperties': false,
    },
    'TimelineItem': <String, Object?>{
      'type': 'object',
      'description': 'An event on an Ai6Timeline.',
      'properties': <String, Object?>{
        'at': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicNumber',
        },
        'label': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
        'detail': <String, Object?>{
          '\$ref': 'https://a2ui.org/specification/v1_0/common_types.json#/\$defs/DynamicString',
        },
      },
      'required': <Object?>['at', 'label'],
      'unevaluatedProperties': false,
    },
    'anyComponent': <String, Object?>{
      'oneOf': <Object?>[
        <String, Object?>{'\$ref': '#/components/Ai6View'},
        <String, Object?>{'\$ref': '#/components/Column'},
        <String, Object?>{'\$ref': '#/components/Row'},
        <String, Object?>{'\$ref': '#/components/Ai6Text'},
        <String, Object?>{'\$ref': '#/components/Ai6Table'},
        <String, Object?>{'\$ref': '#/components/Ai6KeyValues'},
        <String, Object?>{'\$ref': '#/components/Ai6Chart'},
        <String, Object?>{'\$ref': '#/components/Ai6Schedule'},
        <String, Object?>{'\$ref': '#/components/Ai6Graph'},
        <String, Object?>{'\$ref': '#/components/Ai6Svg'},
        <String, Object?>{'\$ref': '#/components/Ai6Card'},
        <String, Object?>{'\$ref': '#/components/Ai6Timeline'},
        <String, Object?>{'\$ref': '#/components/Ai6Diff'},
        <String, Object?>{'\$ref': '#/components/Ai6Form'},
      ],
    },
    'anyFunction': <String, Object?>{
      'oneOf': <Object?>[
        <String, Object?>{'\$ref': '#/functions/required'},
        <String, Object?>{'\$ref': '#/functions/regex'},
        <String, Object?>{'\$ref': '#/functions/length'},
        <String, Object?>{'\$ref': '#/functions/numeric'},
        <String, Object?>{'\$ref': '#/functions/email'},
        <String, Object?>{'\$ref': '#/functions/formatString'},
        <String, Object?>{'\$ref': '#/functions/formatNumber'},
        <String, Object?>{'\$ref': '#/functions/formatCurrency'},
        <String, Object?>{'\$ref': '#/functions/formatDate'},
        <String, Object?>{'\$ref': '#/functions/pluralize'},
        <String, Object?>{'\$ref': '#/functions/and'},
        <String, Object?>{'\$ref': '#/functions/or'},
        <String, Object?>{'\$ref': '#/functions/not'},
      ],
    },
  },
};

/// Parsed [CatalogApi] for [ai6CatalogId].
final CatalogApi ai6CatalogApi = Catalog.fromJson(
  ai6CatalogDocument,
  expectedCatalogId: ai6CatalogId,
);

/// Pure, deterministic `rendererOnly` helper functions for [ai6CatalogId] (no `openUrl`, I/O,
/// network, or device access).
List<FunctionImplementation> ai6PureFunctions() => [
  for (final fn in BasicCatalog.v1_0().functions.values)
    if (ai6CatalogApi.functions.containsKey(fn.name)) fn,
];

/// Builds a [CatalogImplementation] pairing every component in [ai6CatalogApi] with its
/// Outer Office widget builder.
CatalogImplementation ai6Catalog(
  Map<String, ComponentWidgetBuilder> builders,
) => CatalogImplementation(
  id: ai6CatalogApi.id,
  components: [
    for (final comp in ai6CatalogApi.components.values)
      ComponentImplementation(
        name: comp.name,
        schema: comp.schema,
        allowedParents: comp.allowedParents,
        allowedChildren: comp.allowedChildren,
        builder:
            builders[comp.name] ??
            (throw StateError('Missing widget builder for ${comp.name}')),
      ),
  ],
  functions: ai6PureFunctions(),
  schemaDialect: ai6CatalogApi.schemaDialect,
  schemaId: ai6CatalogApi.schemaId,
  title: ai6CatalogApi.title,
  description: ai6CatalogApi.description,
  protocolVersion: ai6CatalogApi.protocolVersion,
  instructions: ai6CatalogApi.instructions,
  definitions: ai6CatalogApi.definitions,
);
