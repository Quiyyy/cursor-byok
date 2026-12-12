// Strings match bare identifiers. Use {name, notation:'bracket'} for literal
// computed properties. Optional workbench.observations adds named counts to
// the facts passed to recognizeWorkbenchLayout.
export const structureFeatures = {
  host: {turnContexts:['contextInjection'], stateNotifications:['onInjectionStateChange']},
  workbench: {combinedAssignments:['_agentHostEnabled'], topologyAssignments:['_topologyEnabled'], hostQueries:['isCursorAgentHostEnabled']},
};

// Identify a supported layout from observations of the installed build.
export function recognizeHostLayout({entry, chunks}) {
  if (entry.controlPairs === 1 && chunks.controlPairs === 0) return 'entry';
  if (entry.controlPairs === 0 && chunks.controlPairs === 1) return 'lazy-chunk';
  return null;
}

export function recognizeWorkbenchLayout({combinedAssignments, topologyAssignments, hostQueries}) {
  if (combinedAssignments === 1 && topologyAssignments === 0) return 'combined';
  if (combinedAssignments === 0 && topologyAssignments === 1 && hostQueries === 1) return 'split';
  return null;
}
