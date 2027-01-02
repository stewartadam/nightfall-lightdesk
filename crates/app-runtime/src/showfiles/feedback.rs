// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Command completion and operator feedback for showfile workflows.

use super::*;

/// Emits successful save completion and its operator-facing toast.
pub(super) fn write_showfile_saved_feedback(
    command_id: CommandId,
    responder: &mut CommandResponder,
    ui_notifications: &mut MessageWriter<UiNotification>,
) {
    succeed_showfile_command(responder, command_id);
    ui_notifications.write(UiNotification::toast(ToastLevel::Success, "Showfile saved"));
}

/// Tells the operator which files a save left out because a show cannot store their names.
pub(super) fn write_files_left_out_feedback(
    left_out: &[String],
    ui_notifications: &mut MessageWriter<UiNotification>,
) {
    if left_out.is_empty() {
        return;
    }
    ui_notifications.write(UiNotification::toast(
        ToastLevel::Error,
        format!(
            "Saved without {}. A file name in a show cannot have a colon or a backslash.",
            left_out.join(", ")
        ),
    ));
}

/// Notifies the UI that the backend-confirmed current showfile changed.
pub(super) fn write_current_showfile_changed(
    name: Option<String>,
    id: Option<ShowfileId>,
    ui_notifications: &mut MessageWriter<UiNotification>,
) {
    ui_notifications.write(UiNotification::current_showfile_changed(name).with_showfile_id(id));
}

/// Emits successful import completion and its operator-facing toast.
pub(super) fn write_showfile_imported_feedback(
    event: &CommandEnvelope<ShowfileCommand>,
    responder: &mut CommandResponder,
    ui_notifications: &mut MessageWriter<UiNotification>,
) {
    succeed_showfile_command(responder, event.command_id);
    ui_notifications.write(UiNotification::toast(
        ToastLevel::Success,
        "Showfile imported",
    ));
}

/// Reports successful completion for one directly handled showfile command.
pub(super) fn succeed_showfile_command(responder: &mut CommandResponder, command_id: CommandId) {
    if let Err(error) = responder.succeed(command_id) {
        tracing::error!(%error, "showfile_command_completion_failed");
    }
}

/// Reports a structured failure for one directly handled showfile command.
pub(super) fn fail_showfile_command(
    responder: &mut CommandResponder,
    command_id: CommandId,
    message: String,
) {
    if let Err(error) = responder.fail(
        command_id,
        CommandError::new("showfile.command_failed", message),
    ) {
        tracing::error!(%error, "showfile_command_failure_failed");
    }
}
