//! Generate typed, in-process invokers for the shared desktop command signatures.
//! No network listener, shell evaluation, or webview IPC.
use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, FnArg, ItemFn, Pat, Type};

#[proc_macro_attribute]
pub fn command(_: TokenStream, input: TokenStream) -> TokenStream {
    let f = parse_macro_input!(input as ItemFn);
    let ident = &f.sig.ident;
    let command = ident.to_string();
    // Only create invokers for operations wired to a native control.
    // Never register general credential, key generation, shell or account
    // deletion commands on the native dispatcher.
    if !matches!(
        command.as_str(),
        "ssh_list_remote_dir"
            | "ssh_read_remote_text_file"
            | "ssh_create_remote_dir"
            | "ssh_remove_remote_entry"
            | "ssh_write_remote_text_file"
            | "ssh_upload_file"
            | "ssh_download_file"
            | "ssh_cancel_transfer"
            | "ssh_start_tunnel"
            | "ssh_list_tunnels"
            | "ssh_stop_tunnel"
            | "ai_set_api_key"
            | "ai_clear_api_key"
            | "ai_test_connection"
            | "ai_chat_start"
            | "ai_chat_cancel"
            | "auraxlab_account_state"
            | "auraxlab_account_refresh"
            | "auraxlab_account_login"
            | "auraxlab_account_logout"
            | "auraxlab_account_pause_console"
            | "auraxlab_account_enable_console"
            | "auraxlab_request_email_code"
            | "auraxlab_verify_email_code"
            | "auraxlab_register"
            | "set_sync_config"
            | "get_sync_config"
            | "cloud_sync_test_connection"
            | "cloud_sync_pull"
            | "cloud_sync_now"
            | "create_bookmark_share"
            | "revoke_bookmark_share"
            | "list_bookmark_shares"
            | "redeem_bookmark_share"
            | "list_bookmark_subscriptions"
            | "forget_bookmark_subscription"
            | "refresh_bookmark_subscription"
            | "remember_bookmark_subscription"
            | "preview_bookmark_import"
            | "apply_bookmark_import"
            | "assist_join"
            | "write_assist_input"
            | "close_assist_session"
            | "assist_request_control"
            | "assist_release_control"
            | "assist_start"
            | "assist_stop"
            | "assist_extend"
            | "assist_status"
            | "assist_switch_session"
            | "assist_respond_join"
            | "assist_set_role"
            | "assist_revoke_all_control"
            | "assist_kick"
            | "relay_list_devices"
            | "relay_connect"
            | "write_relay_input"
            | "close_relay_session"
            | "relay_provider_status"
            | "relay_request_control"
            | "relay_release_control"
            | "relay_respond_knock"
            | "relay_set_control"
            | "relay_revoke_all_control"
            | "relay_kick"
            | "cloud_bridge_status"
            | "cloud_bridge_set_relay_policy"
            | "cloud_bridge_share_session"
            | "cloud_bridge_stop_share"
    ) {
        return quote!(#f).into();
    }
    let mut keys = Vec::new();
    let mut args = Vec::new();
    for input in &f.sig.inputs {
        let FnArg::Typed(arg) = input else {
            return quote!(#f).into();
        };
        let Pat::Ident(name) = &*arg.pat else {
            return quote!(#f).into();
        };
        let key = name.ident.to_string();
        let ty = &arg.ty;
        let kind = match &**ty {
            Type::Path(path) => path.path.segments.last().unwrap().ident.to_string(),
            _ => String::new(),
        };
        args.push(match kind.as_str() {
            "AppHandle" => quote!(handle.clone()),
            "State" => quote!(crate::Manager::state(&handle)),
            _ => {
                keys.push(key.clone());
                quote!(serde_json::from_value::<#ty>(values[#key].clone())
                     .map_err(|_|format!("Missing or invalid field {}",#key))?)
            }
        });
    }
    let wait = f.sig.asyncness.map(|_| quote!(.await));
    let check = match &f.sig.output {
        syn::ReturnType::Type(_, t) if matches!(&**t,Type::Path(p) if p.path.segments.last().unwrap().ident=="Result") =>
        {
            quote!(?)
        }
        _ => quote!(),
    };
    quote! {
        #f
        inventory::submit!{
            crate::Command {
                name:#command, keys:&[#(#keys),*],
                call: |handle,values| Box::pin(async move {
                    let output = #ident(#(#args),*) #wait #check;
                    serde_json::to_value(output).map_err(|e| e.to_string())
                })
            }
        }
    }
    .into()
}
