// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! AST converter for typed `store fix <ids> "<make>" "<model>" <mode>` commands.

use nightfall_cmd_parse::{ast, conv};
use nightfall_engine::prelude::*;
use nightfall_fixtures::FixtureCommand;

use crate::create_builtin_fixture;

#[cfg(test)]
mod tests;

/// Converts typed fixture store commands into one `StoreFixture` per ID, built from the
/// built-in fixture type the command names.
pub struct BuiltinFixtureAstConverter;

impl AstConvert for BuiltinFixtureAstConverter {
    /// Builds a fixture of the named built-in type for every ID in the command, and
    /// declines every other command so the remaining converters can take it.
    fn convert(ast: &ast::CommandAst) -> Result<Vec<DynEnginePayload>, DispatchError> {
        let ast::CommandAst::General(ast::GeneralCommandAst::StoreFixture(fixture_ast)) = ast
        else {
            return Err(DispatchError::NotApplicable);
        };
        let ids = conv::identifier_expression_to_idexpr(&fixture_ast.id)
            .map_err(|_| DispatchError::ConversionFailed("invalid fixture ID".to_string()))?
            .expand();
        if ids.is_empty() {
            return Err(DispatchError::ConversionFailed(
                "invalid fixture ID".to_string(),
            ));
        }
        let make = fixture_ast.make.0.trim_matches('"');
        let model = fixture_ast.model.0.trim_matches('"');
        let mode = fixture_ast.mode.0;
        ids.into_iter()
            .map(|id| {
                create_builtin_fixture(id, make, model, mode)
                    .map(|fixture| {
                        Box::new(FixtureCommand::StoreFixture(fixture)) as DynEnginePayload
                    })
                    .ok_or_else(|| {
                        DispatchError::ConversionFailed(format!(
                            "unknown fixture make/model: {make} {model}"
                        ))
                    })
            })
            .collect()
    }
}
