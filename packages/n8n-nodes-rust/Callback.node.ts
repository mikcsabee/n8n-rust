import {
	NodeConnectionTypes,
	type IExecuteFunctions,
	type INodeExecutionData,
	type INodeType,
	type INodeTypeDescription,
} from 'n8n-workflow';

/**
 * The Callback node: the Values item may carry a `callback` field. When it
 * is a function (a caller-side hook passed in through the flow inputs) it is
 * invoked with the current item's json. The item passes through unchanged
 * either way — in n8n the function can only ever arrive pinned from the same
 * process, which the conformance recordings never do, so recording runs are
 * plain pass-throughs.
 */
export class Callback implements INodeType {
	description: INodeTypeDescription = {
		displayName: 'Callback',
		name: 'callback',
		group: ['input'],
		version: 1,
		description: 'Invokes the Values callback when present, then passes the item through',
		defaults: {
			name: 'Callback',
		},
		inputs: [NodeConnectionTypes.Main],
		outputs: [NodeConnectionTypes.Main],
		usableAsTool: true,
		properties: [],
	};

	async execute(this: IExecuteFunctions): Promise<INodeExecutionData[][]> {
		const items = this.getInputData();

		for (const item of items) {
			const callback = item.json.callback;
			if (typeof callback === 'function') {
				await callback(item.json);
			}
		}

		return [items];
	}
}
