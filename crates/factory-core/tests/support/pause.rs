use factory_core::{AUTHORITY_PROGRAM_ACCOUNT_ID, Error, Message, compute_factory_seed, handle};
use lee_core::{
    account::{AccountId, Actor},
    program::ReceiveInput,
};

pub fn check<T: borsh::BorshSerialize>(
    mut input: ReceiveInput,
    config: Vec<u8>,
    program: AccountId,
    pool: Actor,
    salt: [u8; 32],
    legacy: bool,
    expected: impl Fn(bool) -> T,
) {
    let saved = curve_core::Config::decode(&config).unwrap();
    let namespace = saved.namespace;
    let previous = saved.emergency.authority();
    let current = AccountId::new([53; 32]);
    let config_actor = Actor::new(curve_core::compute_config_pda(namespace, program), program);
    let transferred = curve_core::handle(
        &ReceiveInput {
            receiver: config_actor,
            from: Some(Actor::new(previous, program)),
            grants: Default::default(),
            pre_state: config.into(),
            message: borsh::to_vec(&curve_core::Message::TransferEmergencyAuthority {
                namespace,
                new_authority: current,
            })
            .unwrap(),
        },
        input.receiver.program_account_id,
    )
    .unwrap()
    .post_state
    .unwrap();
    input.from = None;
    for paused in [true, false] {
        for emergency_authority in [AccountId::new([42; 32]), namespace, previous, current] {
            let command = if legacy {
                Message::SetWeightedPaused {
                    emergency_authority,
                    paused,
                }
            } else {
                Message::SetPaused {
                    emergency_authority,
                    paused,
                }
            };
            input.message = borsh::to_vec(&command).unwrap();
            input.grants = [Actor::new(
                emergency_authority,
                AUTHORITY_PROGRAM_ACCOUNT_ID,
            )]
            .into();
            assert_eq!(handle(&input).err(), Some(Error::Unauthorized));
            input.grants = [Actor::new(emergency_authority, program)].into();
            let read = handle(&input).unwrap();
            assert_eq!(read.sync_messages.len(), 1);
            assert_eq!(read.sync_messages[0].to, config_actor);
            let response = curve_core::handle(
                &ReceiveInput {
                    receiver: config_actor,
                    from: Some(input.receiver),
                    grants: Default::default(),
                    pre_state: transferred.clone(),
                    message: read.sync_messages[0].message.clone(),
                },
                input.receiver.program_account_id,
            )
            .unwrap();
            let mut reply = ReceiveInput {
                receiver: input.receiver,
                from: Some(pool),
                grants: Default::default(),
                pre_state: read.post_state.unwrap(),
                message: response.sync_messages[0].message.clone(),
            };
            assert_eq!(handle(&reply).err(), Some(Error::Unauthorized));
            reply.from = Some(config_actor);
            if emergency_authority != current {
                assert_eq!(handle(&reply).err(), Some(Error::Unauthorized));
                continue;
            }
            let result = handle(&reply).unwrap();
            assert_eq!(result.post_state.as_ref(), Some(&input.pre_state));
            assert_eq!(result.sync_messages.len(), 1);
            let call = &result.sync_messages[0];
            assert_eq!(call.to, pool);
            assert_eq!(
                call.pda_seeds,
                [compute_factory_seed(namespace, salt)].into()
            );
            assert_eq!(call.message, borsh::to_vec(&expected(paused)).unwrap());
        }
    }
}
