// Generated from the synthetic CLI by generate-fixtures.mjs.
import type { Catalog, CatalogFlow, LabCase } from '../src/lib/types/workbench';

export const catalog = {
  "schema": 1,
  "protocol": 1,
  "flows": [
    {
      "slug": "parcel",
      "label": "Parcel check",
      "lab": true
    },
    {
      "slug": "routing",
      "label": "Parcel routing",
      "lab": false
    },
    {
      "slug": "survey",
      "label": "Delivery survey",
      "lab": false
    }
  ]
} satisfies Pick<Catalog,'schema'|'protocol'> & {
  flows: Pick<CatalogFlow,'slug'|'label'|'lab'>[];
};

export const labCases = [
  {
    "title": "Still in transit",
    "inputs": {
      "text": "false"
    },
    "valid": true
  }
] satisfies LabCase[];
