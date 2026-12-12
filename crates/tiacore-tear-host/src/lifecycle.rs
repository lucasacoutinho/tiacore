use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::{fmt::Debug, marker::PhantomData};
use tear_host::{
    expect_eq, g, Choice, ErasedTest, Failure, GenDesc, Host, HostCtx, Hosts, Sent, Test, TestInfo,
    World,
};

pub trait Lifecycle: Send + Sync + 'static {
    const ID: &str;
    const DESCRIPTION: &str;

    type Action: Serialize + DeserializeOwned + Send;
    type Model: Default + Serialize + Send + 'static;
    type App: Default + Send + 'static;
    type Observation: Serialize + DeserializeOwned + Debug + PartialEq;

    fn choices(model: &Self::Model) -> Vec<Choice<Self::Action>>;
    fn advance(model: &mut Self::Model, action: Self::Action) -> Self::Observation;
    fn apply(app: &mut Self::App, action: Self::Action) -> Result<Self::Observation, Failure>;
}

struct Driver<L>(PhantomData<L>);

pub fn test<L: Lifecycle>() -> Box<dyn ErasedTest> {
    Box::new(Driver::<L>(PhantomData))
}

pub fn generated<A>(
    name: &'static str,
    fields: impl IntoIterator<Item = (&'static str, GenDesc)>,
) -> Choice<A> {
    Choice::generated(
        name,
        g::object(std::iter::once(("kind", g::constant(name))).chain(fields)),
    )
}

impl<L: Lifecycle> Host for Driver<L> {
    type App = L::App;
    type Action = L::Action;
    type Reply = L::Observation;
    type Snap = ();

    fn open(&self, _: &HostCtx) -> Result<Self::App, Failure> {
        Ok(Self::App::default())
    }

    fn act(
        &self,
        app: &mut Self::App,
        action: Self::Action,
        _: &HostCtx,
    ) -> Result<Self::Reply, Failure> {
        L::apply(app, action)
    }
}

impl<L: Lifecycle> Test for Driver<L> {
    type State = L::Model;
    type Action = L::Action;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: L::ID.to_owned(),
            description: Some(L::DESCRIPTION.to_owned()),
            max_steps: Some(32),
            ..TestInfo::default()
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host(L::ID, Self(PhantomData))
    }

    fn state(&self) -> Self::State {
        Self::State::default()
    }

    fn choices(&self, world: &World<'_, Self::State>) -> Vec<Choice<Self::Action>> {
        L::choices(world.state)
    }

    fn act(&self, world: &mut World<'_, Self::State>, action: Self::Action) -> Result<(), Failure> {
        world.send(L::ID, action);
        Ok(())
    }

    fn reply(
        &self,
        world: &mut World<'_, Self::State>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let observed: L::Observation = serde_json::from_value(reply)
            .map_err(|err| Failure::assert(L::ID, format!("invalid host reply: {err}")))?;
        let expected = L::advance(world.state, sent.decode()?);
        expect_eq!(L::ID, observed, expected);
        Ok(())
    }
}
