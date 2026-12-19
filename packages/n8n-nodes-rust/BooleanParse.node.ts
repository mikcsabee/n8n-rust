import {
	NodeConnectionTypes,
	NodeOperationError,
	type IExecuteFunctions,
	type INode,
	type INodeExecutionData,
	type INodeType,
	type INodeTypeDescription,
} from 'n8n-workflow';

/**
 * Cleans an LLM response that may be wrapped in a markdown code fence,
 * e.g. ```json\ntrue\n``` -> true.
 */
function stripCodeFence(raw: string): string {
	return raw
		.trim()
		.replace(/^```(?:json)?\s*/i, '')
		.replace(/\s*```$/, '')
		.trim();
}

/**
 * Resolves the boolean value from the given item. Accepts:
 * - an already parsed boolean in `json.text` or `json.output`
 * - an object with an `output` field (e.g. from an LLM node response)
 * - a string containing plain text or JSON text, optionally wrapped in a
 *   markdown code fence.
 */
function resolveBoolean(node: INode, itemIndex: number, json: Record<string, unknown>): boolean {
	const raw = json.text ?? json.output;

	if (raw === undefined || raw === null) {
		throw new NodeOperationError(node, 'No text or output field found in input item', {
			itemIndex,
		});
	}

	let value: unknown = raw;

	// Accept a parsed object, plain text, or JSON text.
	if (typeof value === 'string') {
		const cleaned = stripCodeFence(value);

		try {
			value = JSON.parse(cleaned);
		} catch {
			throw new NodeOperationError(node, `Invalid boolean response: ${cleaned}`, { itemIndex });
		}
	}

	if (value && typeof value === 'object') {
		value = (value as Record<string, unknown>).output;
	}

	if (typeof value !== 'boolean') {
		throw new NodeOperationError(node, `Expected boolean, received: ${JSON.stringify(value)}`, {
			itemIndex,
		});
	}

	return value;
}

export class BooleanParse implements INodeType {
	description: INodeTypeDescription = {
		displayName: 'BooleanParse',
		name: 'booleanParse',
		group: ['transform'],
		version: 1,
		description: 'Parses a boolean value (from an LLM response)',
		defaults: {
			name: 'BooleanParse',
		},
		inputs: [NodeConnectionTypes.Main],
		outputs: [NodeConnectionTypes.Main],
		usableAsTool: true,
		properties: [],
	};

	async execute(this: IExecuteFunctions): Promise<INodeExecutionData[][]> {
		const items = this.getInputData();
		const node = this.getNode();

		const returnData: INodeExecutionData[] = [];

		for (let itemIndex = 0; itemIndex < items.length; itemIndex++) {
			const item = items[itemIndex];

			returnData.push({
				json: {
					...item.json,
					output: resolveBoolean(node, itemIndex, item.json),
				},
				pairedItem: item.pairedItem ?? { item: itemIndex },
			});
		}

		return [returnData];
	}
}
