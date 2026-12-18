use curve_core::token_custody::ata_actor;
use factory_core::{LbpCreationStage, Message};
use lee_core::{
    account::Actor,
    program::{ReceiveInput, Response, StateReply, SyncMessage},
};

pub struct Creation {
    factory: Actor,
    namespace: Actor,
    deposit_response: SyncMessage,
    continuations: [SyncMessage; 3],
}

impl Creation {
    pub fn new(input: &ReceiveInput, response: &Response) -> Self {
        let stages = [
            LbpCreationStage::Depositing,
            LbpCreationStage::Allocated,
            LbpCreationStage::PoolPrepared,
        ];
        let (namespace, program, creator, expected) =
            match borsh::from_slice(&input.message).unwrap() {
                Message::CreateFactoryPool {
                    namespace,
                    curve_program_id,
                    creator,
                    now,
                    ..
                } => (
                    namespace,
                    curve_program_id,
                    creator,
                    stages.map(|_| Message::ContinueCreation { creator, now }),
                ),
                Message::CreateFixedPriceLbp { inputs } => (
                    inputs.namespace,
                    inputs.namespace_program_id,
                    inputs.creator,
                    stages.map(|expected_stage| Message::ContinueFixedPriceCreation {
                        expected_stage,
                        creator: inputs.creator,
                        now: inputs.now,
                    }),
                ),
                Message::CreateWeightedLbp { inputs } => (
                    inputs.namespace,
                    inputs.namespace_program_id,
                    inputs.creator,
                    stages.map(|expected_stage| Message::ContinueWeightedCreation {
                        expected_stage,
                        creator: inputs.creator,
                    }),
                ),
                _ => panic!("expected a create message"),
            };
        let [read, deposit_response, continuations @ ..] = response.sync_messages.as_slice() else {
            panic!("expected a namespace read and queued setup calls");
        };
        assert!(read.grants.is_empty());
        let role_actor = Actor::new(creator, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID);
        let funding_actor = ata_actor(creator);
        let role_grants: std::collections::BTreeSet<_> =
            input.grants.get(&role_actor).copied().into_iter().collect();
        assert_eq!(deposit_response.to, input.receiver);
        assert!(deposit_response.pda_seeds.is_empty());
        let mut deposit_grants = role_grants.clone();
        deposit_grants.extend(input.grants.get(&funding_actor).copied());
        assert_eq!(deposit_response.grants, deposit_grants);
        let namespace_actor =
            Actor::new(curve_core::compute_config_pda(namespace, program), program);
        assert_eq!(read.to, namespace_actor);
        assert_eq!(
            borsh::from_slice::<curve_core::Message>(&read.message).unwrap(),
            curve_core::Message::ReadNamespace { namespace }
        );
        let continuations: [SyncMessage; 3] = continuations.to_vec().try_into().unwrap();
        for (call, expected) in continuations.iter().zip(expected) {
            assert_eq!(call.to, input.receiver);
            assert!(call.pda_seeds.is_empty());
            assert_eq!(call.message, borsh::to_vec(&expected).unwrap());
            let mut grants = role_grants.clone();
            if matches!(
                expected,
                Message::ContinueWeightedCreation {
                    expected_stage: LbpCreationStage::PoolPrepared,
                    ..
                }
            ) {
                grants.extend(input.grants.get(&funding_actor).copied());
            }
            assert_eq!(call.grants, grants);
        }
        Self {
            factory: input.receiver,
            namespace: read.to,
            deposit_response: deposit_response.clone(),
            continuations,
        }
    }

    pub fn namespace_reply(&self, response: &Response, bytes: Vec<u8>) -> ReceiveInput {
        ReceiveInput {
            receiver: self.factory,
            from: Some(self.namespace),
            grants: Default::default(),
            pre_state: response.post_state.clone().unwrap(),
            message: borsh::to_vec(&StateReply {
                state: bytes.into(),
            })
            .unwrap(),
        }
    }

    pub fn finish_deposit(&self, ready: &Response) -> Response {
        Self::finish_call(self.factory, &self.deposit_response, ready).unwrap()
    }

    pub fn finish_call(
        factory: Actor,
        call: &SyncMessage,
        ready: &Response,
    ) -> Result<Response, factory_core::Error> {
        assert!(ready.sync_messages.is_empty());
        let mut response = factory_core::handle(&Self::delivery(factory, call, ready))?;
        response.validity = ready.validity.intersect(response.validity).unwrap();
        Ok(response)
    }

    pub fn assert_rejects_external_continuation(&self, previous: &Response) {
        let mut input = self.continuation(previous, LbpCreationStage::Depositing);
        for sender in [
            None,
            Some(Actor::new(
                self.namespace.account_id,
                self.factory.program_account_id,
            )),
            Some(Actor::new(
                self.factory.account_id,
                self.namespace.program_account_id,
            )),
        ] {
            input.from = sender;
            assert_eq!(
                factory_core::handle(&input).err(),
                Some(factory_core::Error::Unauthorized)
            );
        }
    }

    pub fn continuation(&self, previous: &Response, stage: LbpCreationStage) -> ReceiveInput {
        let index = match stage {
            LbpCreationStage::Depositing => 0,
            LbpCreationStage::Allocated => 1,
            LbpCreationStage::PoolPrepared => 2,
            LbpCreationStage::Complete => panic!("creation is already complete"),
        };
        Self::delivery(self.factory, &self.continuations[index], previous)
    }

    fn delivery(factory: Actor, call: &SyncMessage, previous: &Response) -> ReceiveInput {
        ReceiveInput {
            receiver: call.to,
            from: Some(factory),
            grants: call.grants.clone(),
            pre_state: previous.post_state.clone().unwrap(),
            message: call.message.clone(),
        }
    }
}
