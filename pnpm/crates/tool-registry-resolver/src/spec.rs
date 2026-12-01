//! The specifier of a registry tool.

/// A registry tool a manifest asks for.
pub type ToolSpec<'a> = pnpm_tool_protocol::RegistryToolRequest<'a>;
