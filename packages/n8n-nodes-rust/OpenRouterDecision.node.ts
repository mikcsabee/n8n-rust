import { jsonParse, NodeApiError, NodeConnectionTypes, NodeOperationError } from 'n8n-workflow';
import type {
	IDataObject,
	IExecuteFunctions,
	INode,
	INodeExecutionData,
	INodeType,
	INodeTypeDescription,
	JsonObject,
} from 'n8n-workflow';

const DEFAULT_BASE_URL = 'https://openrouter.ai/api';
const DECISIONS_PATH = '/alpha/decisions';

/**
 * Resolves a JSON-type node parameter to an object. The editor hands over an
 * already-parsed object for static JSON, but a string when the parameter
 * contains an expression, so parse it when needed.
 */
function asJsonParameter(
	node: INode,
	value: unknown,
	parameterName: string,
	itemIndex: number,
): IDataObject {
	if (value === undefined || value === null || value === '') {
		throw new NodeOperationError(node, `${parameterName} is required`, { itemIndex });
	}

	if (typeof value === 'object' && !Array.isArray(value)) {
		return value as IDataObject;
	}

	try {
		const parsed = jsonParse<IDataObject>(value as string);
		if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
			throw new Error('Expected object');
		}
		return parsed;
	} catch {
		throw new NodeOperationError(node, `${parameterName} must be valid JSON`, { itemIndex });
	}
}

/**
 * Rounds to at most 2 decimal places, e.g. 0.016666… becomes 0.02.
 */
function round(value: number): number {
	return Math.round(value * 100) / 100;
}

/**
 * Computes stats over answers of type "noul": min, max and average of their
 * numeric utility values, rounded to at most 2 decimal places.
 */
function computeAnswerStats(answers: IDataObject): IDataObject {
	let min = Number.POSITIVE_INFINITY;
	let max = Number.NEGATIVE_INFINITY;
	let sum = 0;
	let count = 0;

	for (const answer of Object.values(answers)) {
		if (typeof answer !== 'object' || answer === null) {
			continue;
		}
		const answerObject = answer as IDataObject;
		if (answerObject.type !== 'noul') {
			continue;
		}
		const value = Number(answerObject.noul);
		if (!Number.isFinite(value)) {
			continue;
		}
		min = Math.min(min, value);
		max = Math.max(max, value);
		sum += value;
		count++;
	}

	if (count === 0) {
		return {};
	}

	return {
		min: round(min),
		max: round(max),
		average: round(sum / count),
	};
}

export class OpenRouterDecision implements INodeType {
	description: INodeTypeDescription = {
		displayName: 'OpenRouter Decision',
		name: 'openRouterDecision',
		group: ['transform'],
		version: 1,
		description: 'Ask an OpenRouter model to make a decision',
		defaults: {
			name: 'OpenRouter Decision',
		},
		inputs: [NodeConnectionTypes.Main],
		outputs: [NodeConnectionTypes.Main],
		usableAsTool: true,
		credentials: [
			{
				name: 'openRouterApi',
				required: true,
			},
		],
		properties: [
			{
				displayName: 'Model',
				name: 'model',
				type: 'string',
				required: true,
				default: '',
				description:
					'The model which will make the decision. See <a href="https://openrouter.ai/models">models</a>.',
			},
			{
				displayName: 'State',
				name: 'state',
				type: 'json',
				required: true,
				default: '',
				placeholder: '{ "game": "…", "mechanics": "…", "goal_score": 500 }',
				description:
					'The state to send to the model, e.g. the game, its mechanics and the current scores',
			},
			{
				displayName: 'Questions',
				name: 'questions',
				type: 'json',
				required: true,
				default: '',
				placeholder:
					'{ "next_hop": { "type": "choice", "instructions": "…", "criteria": { "p1": { "climb_px": 250 } } } }',
				description:
					'The questions to ask, keyed by question name. Each question has a type, instructions and its criteria as named options.',
			},
			{
				displayName: 'Options',
				name: 'options',
				placeholder: 'Add option',
				description: 'Additional options',
				type: 'collection',
				default: {},
				options: [
					{
						displayName: 'Base URL',
						name: 'baseUrl',
						type: 'string',
						default: DEFAULT_BASE_URL,
						description:
							'Must match the OpenRouter endpoint configured by the host.',
					},
					{
						displayName: 'Timeout',
						name: 'timeout',
						type: 'number',
						default: 60,
						description: 'How long to wait for a response, in seconds',
					},
				],
			},
		],
	};

	async execute(this: IExecuteFunctions): Promise<INodeExecutionData[][]> {
		const items = this.getInputData();
		const node = this.getNode();

		const credentials = await this.getCredentials('openRouterApi');
		const apiKey = credentials.apiKey as string;

		if (!apiKey) {
			throw new NodeOperationError(
				node,
				'OpenRouter API key is missing. Set it in the OpenRouter API credentials.',
			);
		}

		const options = this.getNodeParameter('options', 0, {}) as {
			baseUrl?: string;
			timeout?: number;
		};
		const baseUrl = (process.env.N8N_RUST_OPENROUTER_BASE || DEFAULT_BASE_URL).replace(/\/+$/, '');
		const requested = options.baseUrl?.trim().replace(/\/+$/, '');
		if (requested && requested !== baseUrl) {
			throw new NodeOperationError(node, 'Decision endpoint denied');
		}
		const timeout = (options.timeout ?? 60) * 1000;

		const returnData: INodeExecutionData[] = [];

		for (let itemIndex = 0; itemIndex < items.length; itemIndex++) {
			const model = this.getNodeParameter('model', itemIndex) as string;
			const state = asJsonParameter(
				node,
				this.getNodeParameter('state', itemIndex),
				'State',
				itemIndex,
			);
			const questions = asJsonParameter(
				node,
				this.getNodeParameter('questions', itemIndex),
				'Questions',
				itemIndex,
			);

			try {
				const response = (await this.helpers.httpRequest({
					method: 'POST',
					disableFollowRedirect: true,
					url: `${baseUrl}${DECISIONS_PATH}`,
					headers: {
						Authorization: `Bearer ${apiKey}`,
					},
					body: {
						model,
						state,
						questions,
					},
					json: true,
					timeout,
				})) as IDataObject;

				const decision = response ?? {};
				const answers = (decision.answers ?? {}) as IDataObject;
				const stats = computeAnswerStats(answers);

				returnData.push({
					json: {
						model,
						...decision,
						...(Object.keys(stats).length > 0 ? { stats } : {}),
					},
					pairedItem: { item: itemIndex },
				});
			} catch (error) {
				throw new NodeApiError(node, error as JsonObject, { itemIndex });
			}
		}

		return [returnData];
	}
}
